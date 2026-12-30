//! Verify actual bytes independently of the SFTP v3 seconds-resolution mtime.
//! Retain only a scope and digest for unconfirmed results, never file contents.
use std::io::{self, Seek};

use super::{
    BLOCK, CHANGED, Client, Copy, Digest, Entry, Failure, File, Item, Job, Kind, Location, Read,
    Session, Sha256, Transfer, local_entry,
};

pub(super) const DIFFERENT: &str = "目标内容与原任务不一致，已保留目标，请检查后再处理";
pub(super) const STAGE_CHANGED: &str = "临时目标在校验时发生变化，未发布";

pub(super) fn uncertain(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        TimedOut
            | NotConnected
            | BrokenPipe
            | ConnectionAborted
            | ConnectionReset
            | UnexpectedEof
            | InvalidData
    )
}

#[derive(Default)]
pub(super) struct Manifest(Sha256);

fn field(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

impl Manifest {
    // scan() visits siblings in bytewise order. Include empty directories,
    // item types and path boundaries in addition to the actual file bytes.
    pub(super) fn add(&mut self, item: &Item, hash: Option<[u8; 32]>) {
        field(&mut self.0, &item.relative);
        if let Some(hash) = hash {
            self.0.update([1]);
            self.0
                .update(item.entry.size.unwrap_or_default().to_be_bytes());
            self.0.update(hash);
        } else {
            self.0.update([0]);
        }
    }

    pub(super) fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}

pub(super) fn local_eof(reader: &mut impl Read, mismatch: &str) -> Result<(), String> {
    loop {
        match reader.read(&mut [0u8; 1]) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(mismatch.into()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("无法确认本地文件末尾（{e}）")),
        }
    }
}

// A missing temporary is conclusive only on a live connection. A permission
// error still needs a warning, while a broken transport requires another check.
fn temporary_may_remain(connected: bool, probe: io::Result<()>) -> Result<bool, Failure> {
    if !connected || probe.as_ref().is_err_and(uncertain) {
        return Err(Failure::new("failed", "核查临时项时连接中断，请重连后再核对目标").offline());
    }
    Ok(!matches!(probe, Err(e) if e.kind() == io::ErrorKind::NotFound))
}

impl Transfer {
    pub(super) fn scope(
        &self,
        session: &Session,
        temporary: Option<&str>,
    ) -> Result<String, String> {
        let mut hasher = session.scope()?;
        hasher.update([u8::from(self.upload)]);
        for value in [&self.local_dir, &self.remote_dir, &self.name] {
            field(&mut hasher, value);
        }
        field(&mut hasher, temporary.unwrap_or_default());
        Ok(format!("{:x}", hasher.finalize()))
    }

    // A receipt refers to a single destination. Never re-open the source,
    // create an object or issue a rename as part of this read-only check.
    pub(in crate::files) fn reconcile(
        &self,
        client: &mut Client,
        job: &Job,
        session: &Session,
        receipt: &str,
        temporary: Option<&str>,
    ) -> Result<(), Failure> {
        let Some((scope, expected)) = receipt.split_once('.') else {
            return Err("原任务核对信息不完整".into());
        };
        if expected.len() != 64 || self.scope(session, temporary)? != scope {
            return Err("原任务的主机、配置或目录不匹配，未核对目标".into());
        }
        let root = self.resolve(client, true)?;
        // A temporary may remain after a manual recovery. Probe it first:
        // the destination can move or change while awaiting this SSH reply.
        // No auxiliary request should follow the final destination read.
        if let Some(name) = temporary {
            job.check(session)?;
            super::safe_name(name)?;
            let retained = if self.upload {
                let path = super::child(&self.remote_dir, name);
                let probe = client.lstat(&path).map(|_| ());
                temporary_may_remain(session.connected(), probe)
                    .inspect_err(|_| client.process().stop())?
            } else {
                // This is a sibling of the resolved local destination, not an SSH path.
                super::cleanup::local_temporary_may_remain(&root.local.with_file_name(name))?
            };
            if retained {
                job.unconfirmed_cleanup(name)?;
            }
        }
        let exists = if self.upload {
            client.lstat(&root.remote).map(|_| ())
        } else {
            super::cleanup::probe_local_entry(&root.local)
        };
        if let Err(error) = exists {
            if error.kind() == io::ErrorKind::NotFound {
                return Err(Failure::new(
                    "missing",
                    "未找到最终目标，可稍后再次核对。重新传输前请检查临时项",
                ));
            }
            return Err(error.to_string().into());
        }
        let plan = self.scan(client, job, session, &root, true)?;
        job.phase("checking")?;
        let mut reader = Copy {
            client,
            job,
            session,
            upload: self.upload,
            buffer: vec![0; BLOCK],
            created: super::Staging::Empty,
            creation_unknown: false,
        };
        let result = reader.inspect(&plan, &root, !self.upload, Check::Published)?;
        if result.digest != expected {
            return Err(DIFFERENT.into());
        }
        session.verify()?;
        job.check(session)?;
        Ok(())
    }
}

pub(super) struct Inspection {
    pub(super) digest: String,
    entries: Vec<Entry>,
}

impl Inspection {
    pub(super) fn confirm_same_stage(&self, latest: &Self, local: bool) -> Result<(), String> {
        if self.digest != latest.digest
            || !super::same_entries(&self.entries, &latest.entries, local)
        {
            return Err(STAGE_CHANGED.into());
        }
        Ok(())
    }

    // A parent visited before its children can change while a large child
    // is read. Close each subtree from leaves to root, including empty dirs.
    pub(super) fn revalidate(
        &self,
        plan: &[Item],
        root: &Location,
        local: bool,
        reader: &mut Copy<'_>,
        mismatch: &str,
    ) -> Result<(), String> {
        for (item, expected) in plan.iter().zip(&self.entries).rev() {
            if expected.kind != Kind::Folder && !item.relative.is_empty() {
                continue;
            }
            reader.job.check(reader.session)?;
            let path = root.at(&item.relative);
            let current = path.source(reader.client, local, expected.name.clone())?;
            if !super::same_entry(&current, expected, local) {
                return Err(mismatch.into());
            }
            if expected.kind == Kind::Folder {
                let mut entries = path.contents(reader.client, local)?;
                entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                if !super::same_entries(&entries, &self.entries[item.children.clone()], local) {
                    return Err(mismatch.into());
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Check {
    Source,
    Created,
    Staged,
    Saved,
    Published,
}

type ReadResult = ([u8; 32], Option<Vec<u8>>);

impl Copy<'_> {
    pub(super) fn inspect(
        &mut self,
        plan: &[Item],
        root: &Location,
        local: bool,
        check: Check,
    ) -> Result<Inspection, String> {
        let mismatch = match check {
            Check::Source => CHANGED,
            Check::Created | Check::Staged => STAGE_CHANGED,
            Check::Published | Check::Saved => DIFFERENT,
        };
        let mut result = Manifest::default();
        let mut observed = Vec::with_capacity(plan.len());
        for item in plan {
            self.job.check(self.session)?;
            let path = root.at(&item.relative);
            let before = path.source(self.client, local, item.entry.name.clone())?;
            if before.kind != item.entry.kind
                || before.size != item.entry.size
                || (matches!(check, Check::Source | Check::Published)
                    && !super::same_entry(&before, &item.entry, local))
            {
                return Err(mismatch.into());
            }
            if check == Check::Created && before.kind == Kind::Folder {
                observed.push(before);
                result.add(item, None);
                continue;
            }
            let hash = if before.kind == Kind::Folder {
                // Membership is checked after all children have been inspected.
                None
            } else {
                Some(self.read_digest(&path, local, &before, check, mismatch)?)
            };
            let after = path.source(self.client, local, before.name.clone())?;
            if !super::same_entry(&after, &before, local) {
                return Err(mismatch.into());
            }
            observed.push(before);
            result.add(item, hash);
            if check == Check::Published {
                self.job.finish_item()?;
            }
        }
        if check == Check::Created {
            self.baseline_download(plan, root, &mut observed)?;
        }
        let result = Inspection {
            digest: result.finish(),
            entries: observed,
        };
        result.revalidate(plan, root, local, self, mismatch)?;
        Ok(result)
    }

    fn read_digest(
        &mut self,
        path: &Location,
        local: bool,
        entry: &Entry,
        check: Check,
        mismatch: &str,
    ) -> Result<[u8; 32], String> {
        let size = entry.size.ok_or(mismatch)?;
        if local {
            let mut file =
                File::open(&path.local).map_err(|e| format!("本地校验读取失败（{e}）"))?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if local_entry(entry.name.clone(), &meta) != *entry {
                return Err(mismatch.into());
            }
            let (digest, head) =
                self.hash_blocks(size, check, |_, _, block| file.read_exact(block))?;
            local_eof(&mut file, mismatch)?;
            if let Some(first) = head {
                let sample = &mut self.buffer[..first.len()];
                file.rewind()
                    .and_then(|_| file.read_exact(sample))
                    .map_err(|e| format!("复核本地文件起始内容失败（{e}）"))?;
                if sample != first {
                    return Err(mismatch.into());
                }
            }
            Ok(digest)
        } else {
            let handle = self
                .client
                .open_read(&path.remote)
                .map_err(|e| format!("远程校验读取失败（{e}）"))?;
            let digest = self
                .hash_blocks(size, check, |client, offset, block| {
                    client.read(&handle, offset, block)
                })
                .and_then(|(digest, head)| {
                    self.client
                        .verify_eof(&handle, size)
                        .map_err(|e| format!("无法确认远程文件末尾（{e}）"))?;
                    if let Some(first) = head {
                        let sample = &mut self.buffer[..first.len()];
                        self.client
                            .read(&handle, 0, sample)
                            .map_err(|e| format!("复核远程文件起始内容失败（{e}）"))?;
                        if sample != first {
                            return Err(mismatch.into());
                        }
                    }
                    Ok(digest)
                });
            let close = self.client.close(handle);
            let digest = digest?;
            close.map_err(|e| format!("校验后关闭远程文件失败（{e}）"))?;
            Ok(digest)
        }
    }

    fn hash_blocks(
        &mut self,
        size: u64,
        check: Check,
        mut read: impl FnMut(&mut Client, u64, &mut [u8]) -> io::Result<()>,
    ) -> Result<ReadResult, String> {
        let mut digest = Sha256::new();
        let mut head = None;
        let mut offset = 0;
        while offset < size {
            self.job.check(self.session)?;
            let len = (size - offset).min(BLOCK as u64) as usize;
            let block = &mut self.buffer[..len];
            read(self.client, offset, block).map_err(|e| format!("校验读取失败（{e}）"))?;
            // The first part can change while later requests are in flight.
            // Sample it again on this same handle, without counting extra
            // transfer bytes. This is an additional check, not a snapshot.
            if offset == 0 && size > 32 * 1024 {
                head = Some(block[..4096].to_vec());
            }
            digest.update(&*block);
            offset += len as u64;
            if check == Check::Published {
                self.job.advance(len as u64)?;
            }
        }
        Ok((digest.finalize().into(), head))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_probe_distinguishes_missing_retained_and_interrupted() {
        use io::ErrorKind::*;
        let probe = |kind: io::ErrorKind| Err(io::Error::from(kind));
        assert!(!temporary_may_remain(true, probe(NotFound)).unwrap());
        assert!(temporary_may_remain(true, Ok(())).unwrap());
        assert!(temporary_may_remain(true, probe(PermissionDenied)).unwrap());
        for result in [
            temporary_may_remain(false, probe(NotFound)),
            temporary_may_remain(false, Ok(())),
            temporary_may_remain(true, probe(ConnectionReset)),
            temporary_may_remain(true, probe(TimedOut)),
        ] {
            let failure = result.unwrap_err();
            assert!(failure.disconnected);
            assert_eq!(failure.code, "failed");
        }
    }

    #[test]
    fn last_stage_check_rejects_equal_metadata_and_changed_members() {
        fn snapshot(data: &[u8], empty_dir: bool) -> Inspection {
            let mut entries = vec![Entry {
                name: "payload.bin".into(),
                kind: Kind::File,
                size: Some(data.len() as u64),
                modified: Some(100),
                stamp: None,
            }];
            if empty_dir {
                entries.push(Entry {
                    name: "empty".into(),
                    kind: Kind::Folder,
                    size: None,
                    modified: Some(100),
                    stamp: None,
                });
            }
            Inspection {
                digest: format!("{:x}", Sha256::digest(data)),
                entries,
            }
        }

        let initial = snapshot(b"abc", false);
        assert!(
            initial
                .confirm_same_stage(&snapshot(b"abc", false), true)
                .is_ok()
        );
        let replaced = snapshot(b"xyz", false);
        assert_eq!(initial.entries, replaced.entries);
        assert_eq!(
            initial.confirm_same_stage(&replaced, true).unwrap_err(),
            STAGE_CHANGED
        );
        let mut touched = snapshot(b"abc", false);
        touched.entries[0].modified = Some(101);
        assert!(initial.confirm_same_stage(&touched, true).is_err());
        assert!(
            initial
                .confirm_same_stage(&snapshot(b"abc", true), true)
                .is_err()
        );
    }

    #[test]
    fn local_folder_time_drift_never_hides_changed_members_or_file_stamps() {
        let folder = Entry {
            name: "folder".into(),
            kind: Kind::Folder,
            size: None,
            modified: Some(100),
            stamp: None,
        };
        let a = Inspection {
            digest: "same".into(),
            entries: vec![folder.clone()],
        };
        let mut b = Inspection {
            digest: a.digest.clone(),
            entries: a.entries.clone(),
        };
        b.entries[0].modified = Some(101);
        assert_eq!(a.confirm_same_stage(&b, true).is_ok(), cfg!(windows));
        assert!(a.confirm_same_stage(&b, false).is_err());
        b.entries[0].modified = Some(102);
        assert!(a.confirm_same_stage(&b, true).is_err());
        b.entries[0].modified = None;
        assert!(a.confirm_same_stage(&b, true).is_err());
        b.entries[0].modified = Some(99);
        b.entries[0].name = "renamed".into();
        assert!(a.confirm_same_stage(&b, true).is_err());
        b.entries[0] = folder.clone();
        b.entries.push(folder);
        assert!(a.confirm_same_stage(&b, true).is_err());
        b.entries.remove(0);
        b.entries[0].kind = Kind::File;
        assert!(a.confirm_same_stage(&b, true).is_err());
        let mut file = b.entries[0].clone();
        file.stamp = Some("100000000001".into());
        b.entries[0].stamp = Some("100000000002".into());
        assert!(!super::super::same_entry(&file, &b.entries[0], true));
    }

    #[test]
    fn local_end_requires_a_zero_read_at_the_declared_boundary() {
        let mut file = io::Cursor::new(b"123");
        assert_eq!(local_eof(&mut file, CHANGED).unwrap_err(), CHANGED);
        file.set_position(2);
        assert_eq!(local_eof(&mut file, DIFFERENT).unwrap_err(), DIFFERENT);
        assert!(local_eof(&mut file, CHANGED).is_ok());
        assert!(local_eof(&mut io::empty(), CHANGED).is_ok());
    }

    #[test]
    fn a_read_error_cannot_confirm_end_of_file() {
        struct Failed;
        impl Read for Failed {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::UnexpectedEof.into())
            }
        }
        assert!(local_eof(&mut Failed, DIFFERENT).is_err());
    }
}
