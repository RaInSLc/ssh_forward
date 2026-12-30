use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use ssh_forward_ssh::files::{BLOCK, Client, MAX_ENTRIES, publish_download};
use uuid::Uuid;

use super::{
    directory::{self, Entry, Kind, absent, child, local_entry, remote_entry, safe_name},
    job::{CHANGED, Failure, Job, local_outcome_unknown},
    session::Session,
};

#[path = "cleanup.rs"]
mod cleanup;
use cleanup::Staging;

#[path = "integrity.rs"]
mod integrity;
use integrity::{Check, Manifest, STAGE_CHANGED};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Transfer {
    pub id: Uuid,
    upload: bool,
    local_dir: String,
    remote_dir: String,
    name: String,
    kind: Kind,
    size: Option<u64>,
    modified: Option<u64>,
    stamp: Option<String>,
}

#[derive(Clone)]
struct Location {
    local: PathBuf,
    remote: String,
}

impl Location {
    fn at(&self, relative: &str) -> Self {
        if relative.is_empty() {
            return self.clone();
        }
        Self {
            local: self.local.join(relative),
            remote: child(&self.remote, relative),
        }
    }

    fn source(&self, client: &mut Client, upload: bool, name: String) -> Result<Entry, String> {
        if upload {
            let meta = directory::local_metadata(&self.local).map_err(|e| e.to_string())?;
            Ok(local_entry(name, &meta))
        } else {
            let attrs = client.lstat(&self.remote).map_err(|e| e.to_string())?;
            Ok(remote_entry(name, attrs))
        }
    }

    fn available(&self, client: &mut Client, upload: bool) -> Result<(), String> {
        if upload {
            absent(client.lstat(&self.remote))
        } else {
            absent(fs::symlink_metadata(&self.local))
        }
    }
}

// Directory timestamps on Windows shares can cross a second between
// consecutive lookups. Only compare this way inside a scanned transfer:
// enumeration and the complete content manifest still have to match.
fn same_entry(a: &Entry, b: &Entry, local: bool) -> bool {
    a == b
        || (cfg!(windows)
            && local
            && a.kind == Kind::Folder
            && b.kind == Kind::Folder
            && a.name == b.name
            && a.size == b.size
            && a.stamp == b.stamp
            && matches!((a.modified, b.modified), (Some(x), Some(y)) if x.abs_diff(y) == 1))
}

fn same_entries(a: &[Entry], b: &[Entry], local: bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_entry(x, y, local))
}

struct Item {
    relative: String,
    entry: Entry,
    depth: usize,
    children: std::ops::Range<usize>,
}

impl Location {
    fn contents(&self, client: &mut Client, local: bool) -> Result<Vec<Entry>, String> {
        if local {
            directory::local_entries(&self.local)
        } else {
            directory::remote_entries(client, &self.remote)
        }
    }
}

impl Transfer {
    fn scan(
        &self,
        client: &mut Client,
        job: &Job,
        session: &Session,
        root: &Location,
        reconcile: bool,
    ) -> Result<Vec<Item>, String> {
        let local = self.upload != reconcile;
        let entry = root.source(client, local, self.name.clone())?;
        if entry.kind != self.kind || entry.size != self.size {
            return Err(if reconcile {
                integrity::DIFFERENT
            } else {
                CHANGED
            }
            .into());
        }
        if !reconcile && (entry.modified != self.modified || entry.stamp != self.stamp) {
            return Err(CHANGED.into());
        }
        let mut plan = vec![Item {
            relative: String::new(),
            entry,
            depth: 0,
            children: 0..0,
        }];
        let mut total = 0u64;
        let mut path_bytes = 0;
        let mut index = 0;
        while index < plan.len() {
            job.check(session)?;
            let item = &plan[index];
            match item.entry.kind {
                Kind::Folder => {
                    let current = root.at(&item.relative);
                    let mut entries = current.contents(client, local)?;
                    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
                    let prefix = item.relative.clone();
                    let depth = item.depth + 1;
                    plan[index].children = plan.len()..plan.len() + entries.len();
                    for entry in entries {
                        safe_name(&entry.name)?;
                        let relative = if prefix.is_empty() {
                            entry.name.clone()
                        } else {
                            child(&prefix, &entry.name)
                        };
                        path_bytes += relative.len();
                        if plan.len() >= MAX_ENTRIES || depth > 64 || path_bytes > 16 * 1024 * 1024
                        {
                            return Err("目录过大或层级过深，请分批传输".into());
                        }
                        plan.push(Item {
                            relative,
                            entry,
                            depth,
                            children: 0..0,
                        });
                    }
                }
                Kind::File => {
                    let len = item.entry.size.ok_or("服务器未提供文件大小")?;
                    total = total.checked_add(len).ok_or("文件总大小超限")?;
                }
                _ => return Err(format!("{}（{}）", directory::LINKS, item.entry.name)),
            }
            index += 1;
            job.scan(plan.len(), total)?;
        }
        Ok(plan)
    }

    fn resolve(&self, client: &mut Client, target_only: bool) -> Result<Location, String> {
        safe_name(&self.name)?;
        directory::remote_path(&self.remote_dir)?;
        let local = if target_only && self.upload {
            // The local source directory may have moved during an outage.
            PathBuf::from(&self.local_dir)
        } else {
            let dir = directory::local_dir(Some(&self.local_dir))?;
            if directory::text(&dir)? != self.local_dir {
                return Err("本地目录路径已变化，请刷新目录".into());
            }
            dir
        };
        if (!target_only || self.upload)
            && client
                .realpath(&self.remote_dir)
                .map_err(|e| e.to_string())?
                != self.remote_dir
        {
            return Err("远程目录路径已变化，请刷新目录".into());
        }
        Ok(Location {
            local: local.join(&self.name),
            remote: child(&self.remote_dir, &self.name),
        })
    }

    pub(super) fn run(
        &self,
        client: &mut Client,
        job: &Job,
        session: &Session,
    ) -> Result<(), Failure> {
        let root = self.resolve(client, false)?;
        root.available(client, self.upload)?;
        let plan = self.scan(client, job, session, &root, false)?;
        job.phase("copying")?;
        let temporary = format!(".ssh-forward-{}.part", Uuid::new_v4());
        let stage = if self.upload {
            Location {
                local: root.local.clone(),
                remote: child(&self.remote_dir, &temporary),
            }
        } else {
            Location {
                local: root.local.with_file_name(&temporary),
                remote: root.remote.clone(),
            }
        };
        let mut copy = Copy {
            client,
            job,
            session,
            upload: self.upload,
            buffer: vec![0; BLOCK],
            created: Staging::Empty,
            creation_unknown: false,
        };
        let result = copy.execute(&plan, &root, &stage, self, &temporary);
        if let Err(mut error) = result {
            // If a RENAME reply was lost, report the staging name only as
            // a possibility. Do not delete anything in an unknown outcome.
            if error.receipt.is_some() {
                // Only an unacknowledged rename can leave the staging path.
                if !matches!(copy.created, Staging::Empty) {
                    error.temporary = Some(temporary);
                }
            } else if copy.creation_unknown || !copy.created.cleanup(&stage.local) {
                error.temporary = Some(temporary);
            }
            return Err(error);
        }
        Ok(())
    }
}

struct Copy<'a> {
    client: &'a mut Client,
    job: &'a Job,
    session: &'a Session,
    upload: bool,
    buffer: Vec<u8>,
    created: Staging,
    creation_unknown: bool,
}

impl Copy<'_> {
    // On SMB a freshly populated folder can initially report its creation
    // time. List children bottom up before establishing the first baseline.
    fn baseline_download(
        &mut self,
        plan: &[Item],
        root: &Location,
        entries: &mut [Entry],
    ) -> Result<(), String> {
        for (i, item) in plan.iter().enumerate().rev() {
            if item.entry.kind != Kind::Folder {
                continue;
            }
            self.job.check(self.session)?;
            let path = root.at(&item.relative);
            let mut list = path.contents(self.client, true)?;
            list.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            if !same_entries(&list, &entries[item.children.clone()], true) {
                return Err(STAGE_CHANGED.into());
            }
            let current = path.source(self.client, true, item.entry.name.clone())?;
            if current.kind != Kind::Folder || current.modified.is_none() {
                return Err(STAGE_CHANGED.into());
            }
            entries[i] = current;
        }
        Ok(())
    }

    fn execute(
        &mut self,
        plan: &[Item],
        root: &Location,
        stage: &Location,
        transfer: &Transfer,
        temporary: &str,
    ) -> Result<(), Failure> {
        let mut sent = Manifest::default();
        for item in plan {
            self.job.check(self.session)?;
            let location = stage.at(&item.relative);
            let current = location.source(self.client, self.upload, item.entry.name.clone())?;
            if !same_entry(&current, &item.entry, self.upload) {
                return Err(CHANGED.into());
            }
            let hash = if item.entry.kind == Kind::Folder {
                if self.upload {
                    let result = self.client.mkdir(&location.remote);
                    self.confirm_creation(result)?;
                } else {
                    let result = directory::create_local_dir(&location.local);
                    self.local_creation(result, "目录")?;
                }
                self.created = Staging::Retain;
                None
            } else {
                Some(self.file(&location, &item.entry)?)
            };
            sent.add(item, hash);
            self.job.finish_item()?;
        }
        self.job.phase("verifying")?;
        let digest = sent.finish();
        let initial = if cfg!(windows) && !self.upload && transfer.kind == Kind::Folder {
            Check::Created
        } else {
            Check::Staged
        };
        let staged = self.inspect(plan, stage, !self.upload, initial)?;
        if staged.digest != digest {
            return Err("临时目标内容校验失败，未发布".into());
        }
        let original = self.inspect(plan, root, self.upload, Check::Source)?;
        if original.digest != digest {
            return Err(CHANGED.into());
        }
        root.available(self.client, self.upload)?;
        let scope = transfer.scope(self.session, None)?;
        let rename_scope = transfer.scope(self.session, Some(temporary))?;
        // A remote source walk can take many round trips. Finish it before
        // checking the local download one last time, including empty folders.
        if !self.upload {
            original.revalidate(plan, root, false, self, CHANGED)?;
        }
        let guard = self.created.protect_download(&stage.local)?;
        let last = self.inspect(plan, stage, !self.upload, Check::Staged)?;
        staged.confirm_same_stage(&last, !self.upload)?;
        if self.upload {
            // A local upload source could change during the remote readback.
            original.revalidate(plan, root, true, self, CHANGED)?;
        }
        self.session.verify()?;
        self.job.check(self.session)?;
        self.created.check_path(&stage.local)?;
        self.job.start_publish()?;
        if self.upload {
            if let Err(error) = self.client.rename(&stage.remote, &root.remote) {
                if !self.client.process().running() || integrity::uncertain(&error) {
                    self.client.process().stop();
                    return Err(Failure::uncertain(format!("{rename_scope}.{digest}")));
                }
                return Err(error.to_string().into());
            }
        } else {
            publish_download(&stage.local, &root.local)
                .map_err(|e| Failure::local_publish(e, format!("{rename_scope}.{digest}")))?;
        }
        drop(guard);
        // The rename is confirmed. Do not clean up by the old path or treat a
        // later failure as if no bytes had been published. Compare the actual
        // saved object with the original stream, including an explicit EOF.
        self.created = Staging::Empty;
        let verified = (|| -> Result<(), String> {
            self.job.phase("finalizing")?;
            let saved = self.inspect(plan, root, !self.upload, Check::Saved)?;
            if saved.digest != digest {
                return Err(integrity::DIFFERENT.into());
            }
            self.session.verify()?;
            self.job.check(self.session)?;
            Ok(())
        })();
        verified.map_err(|e| Failure::saved(format!("{scope}.{digest}"), e))
    }

    fn file(&mut self, path: &Location, entry: &Entry) -> Result<[u8; 32], String> {
        let size = entry.size.ok_or("缺少文件大小")?;
        let (mut file, handle) = if self.upload {
            let input = File::open(&path.local).map_err(|e| format!("本地读取失败（{e}）"))?;
            let result = self.client.create_new(&path.remote);
            let handle = self.confirm_creation(result)?;
            self.created = Staging::Retain;
            (input, handle)
        } else {
            let output = self.local_creation(create_file(&path.local), "文件")?;
            self.created.record_download(&output);
            let handle = self
                .client
                .open_read(&path.remote)
                .map_err(|e| e.to_string())?;
            (output, handle)
        };
        let mut digest = Sha256::new();
        let copied = (|| -> Result<(), String> {
            let mut offset = 0;
            while offset < size {
                self.job.check(self.session)?;
                let len = (size - offset).min(BLOCK as u64) as usize;
                let block = &mut self.buffer[..len];
                if self.upload {
                    file.read_exact(block)
                        .map_err(|e| format!("本地读取失败（{e}）"))?;
                    self.client
                        .write(&handle, offset, block)
                        .map_err(|e| e.to_string())?;
                } else {
                    self.client
                        .read(&handle, offset, block)
                        .map_err(|e| e.to_string())?;
                    file.write_all(block)
                        .map_err(|e| format!("本地写入失败（{e}）"))?;
                }
                digest.update(&*block);
                offset += len as u64;
                self.job.advance(len as u64)?;
            }
            if self.upload {
                integrity::local_eof(&mut file, CHANGED)?;
            } else {
                self.client
                    .verify_eof(&handle, size)
                    .map_err(|e| format!("无法确认远程文件末尾（{e}）"))?;
                file.sync_all()
                    .map_err(|e| format!("本地写入失败（{e}）"))?;
            }
            Ok(())
        })();
        let written = digest.finalize().into();
        self.created.record_bytes(written);
        drop(file);
        let close = self.client.close(handle);
        copied?;
        close.map_err(|e| format!("关闭远程文件失败（{e}）"))?;
        if &path.source(self.client, self.upload, entry.name.clone())? != entry {
            return Err(CHANGED.into());
        }
        let target = path.source(self.client, !self.upload, entry.name.clone())?;
        if target.kind != Kind::File || target.size != Some(size) {
            return Err("目标文件大小校验未通过".into());
        }
        Ok(written)
    }

    fn local_creation<T>(&mut self, result: std::io::Result<T>, kind: &str) -> Result<T, String> {
        result.map_err(|error| {
            if local_outcome_unknown(&error) {
                self.creation_unknown = true;
            }
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return directory::COLLISION.to_owned();
            }
            format!("本地创建{kind}失败（{error}）")
        })
    }

    // An OPEN/MKDIR can succeed just before the reply is lost. Never remove an
    // unacknowledged object or suppress the possible staging path on disconnect.
    fn confirm_creation<T>(&mut self, result: std::io::Result<T>) -> Result<T, String> {
        result.map_err(|error| {
            if !self.client.process().running() || integrity::uncertain(&error) {
                self.creation_unknown = true;
                self.client.process().stop();
            }
            error.to_string()
        })
    }
}

fn create_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
