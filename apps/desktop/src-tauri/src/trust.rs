use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use ssh_forward_config::{ConfigLock, HostKeyPolicy, SaveCondition, write_with_condition};

#[path = "trust_stage.rs"]
mod stage_file;
#[cfg(test)]
#[path = "trust_stage_tests.rs"]
mod stage_tests;

#[path = "trust_records.rs"]
mod records;
pub(crate) use records::Records;

/// OpenSSH may record a key before either authentication or the second hop completes.
/// Only a still-authorized, ready request may publish its newly accepted keys.
pub(crate) struct KnownHostsStage {
    original: PathBuf,
    staged: PathBuf,
    owner: stage_file::Owner,
    baseline: Option<Vec<u8>>,
    policy: HostKeyPolicy,
}

fn read_hosts(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("读取 SSH 主机信任记录失败（{err}）")),
    }
}

impl KnownHostsStage {
    pub(crate) fn prepare(original: &Path, policy: HostKeyPolicy) -> Result<Self, String> {
        let baseline = read_hosts(original)?;
        let staged = original.with_file_name(format!(".known_hosts-{}", uuid::Uuid::new_v4()));
        #[cfg(unix)]
        let staged = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&staged)
                .map_err(|e| format!("创建临时信任目录失败（{e}）"))?;
            staged.join("known_hosts")
        };
        let mut options = fs::OpenOptions::new();
        options.create_new(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&staged)
            .map_err(|e| format!("创建临时信任记录失败（{e}）"))?;
        let owner = stage_file::Owner::capture(&file, &staged)
            .map_err(|e| format!("无法确认临时信任记录归属，请检查配置目录中的临时项（{e}）"))?;
        let stage = Self {
            owner,
            original: original.into(),
            staged,
            baseline,
            policy,
        };
        let result = file.write_all(stage.baseline.as_deref().unwrap_or_default());
        drop(file);
        result.map_err(|e| format!("准备主机信任记录失败（{e}）"))?;
        Ok(stage)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.staged
    }

    pub(crate) fn commit_for(
        &self,
        meta: &crate::runtime::ActiveTunnelMeta,
    ) -> Result<Records, String> {
        let used = self.commit()?;
        Ok(Records::from_stage(
            meta,
            self.baseline.as_deref().unwrap_or_default(),
            &used,
        ))
    }

    pub(crate) fn commit(&self) -> Result<Vec<u8>, String> {
        if self.policy == HostKeyPolicy::Insecure {
            // Never turn an unchecked key into trust for a later strict connection.
            return Ok(Vec::new());
        }
        let _lock = ConfigLock::acquire(&self.original).map_err(|e| e.to_string())?;
        let current = read_hosts(&self.original)?;
        // Hold the verified reader through publication. OpenSSH may append
        // records but the path must still identify the original stage.
        let (_guard, candidate) = self.owner.read(&self.staged).map_err(|e| {
            format!("无法核实临时信任记录，未提交指纹，请检查配置目录中的临时项（{e}）")
        })?;
        let base = self.baseline.as_deref().unwrap_or_default();
        let disk = current.as_deref().unwrap_or_default();
        if (self.baseline.is_some() && current.is_none()) || !disk.starts_with(base) {
            return Err("握手期间已有信任记录被更改或移除，请重新核对主机指纹".into());
        }
        if candidate == base || self.policy == HostKeyPolicy::Strict {
            if disk != base {
                return Err("握手期间主机信任记录变化，请重新连接以复核指纹".into());
            }
            return Ok(base.to_vec());
        }
        let merged = merge_additions(base, disk, &candidate)?;
        if merged == disk {
            return Ok(candidate);
        }
        let condition = current
            .as_deref()
            .map_or(SaveCondition::MustNotExist, SaveCondition::MustMatchBytes);
        write_with_condition(&self.original, &merged, condition).map_err(|e| e.to_string())?;
        Ok(candidate)
    }
}

impl Drop for KnownHostsStage {
    fn drop(&mut self) {
        if let Err(error) = self.owner.discard(&self.staged)
            && error.kind() != io::ErrorKind::NotFound
        {
            let _ = writeln!(
                io::stderr(),
                "临时信任记录未清理，请核对配置目录中的临时项（{error}）"
            );
        }
    }
}

fn key_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(|byte| *byte == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|s| !s.is_empty())
}

// Merge plain append-only OpenSSH records from parallel starts. Ambiguous aliases,
// patterns, revocations and hashed names require a fresh SSH check against the new file.
fn merge_additions(base: &[u8], disk: &[u8], candidate: &[u8]) -> Result<Vec<u8>, String> {
    let changed = "检测到并发信任记录变更，请核对主机指纹后重试";
    let proposed = candidate.strip_prefix(base).ok_or(changed)?;
    let concurrent = disk.strip_prefix(base).ok_or(changed)?;
    if concurrent.is_empty() {
        return Ok(candidate.to_vec());
    }
    let mut merged = disk.to_vec();
    for record in key_lines(proposed) {
        if key_lines(concurrent).any(|line| line == record) {
            continue;
        }
        let name = plain_name(record).ok_or(changed)?;
        for line in key_lines(concurrent) {
            if plain_name(line).ok_or(changed)?.eq_ignore_ascii_case(name) {
                return Err(changed.into());
            }
        }
        if !merged.is_empty() && !merged.ends_with(b"\n") {
            merged.push(b'\n');
        }
        merged.extend_from_slice(record);
        merged.push(b'\n');
    }
    Ok(merged)
}

fn plain_name(line: &[u8]) -> Option<&[u8]> {
    let mut fields = line
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty());
    let first = fields.next()?;
    fields.next()?;
    fields.next()?;
    (!first.iter().any(|c| b"!*,?|@#".contains(c))).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_both_hops_and_refuses_ambiguous_updates() {
        let a = b"jump type A\n";
        let ab = b"jump type A\ntarget type B\n";
        assert_eq!(merge_additions(b"", a, ab).unwrap(), ab);
        assert_eq!(merge_additions(b"", ab, ab).unwrap(), ab);
        assert!(merge_additions(b"", a, b"JUMP type other\n").is_err());
        assert!(merge_additions(b"", b"@revoked jump type A\n", ab).is_err());
        assert!(merge_additions(a, b"", ab).is_err());
    }

    #[test]
    fn dropped_and_unchecked_requests_never_seed_strict_trust() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let file = dir.join("known_hosts");
        for policy in [HostKeyPolicy::AcceptNew, HostKeyPolicy::Insecure] {
            let stage = KnownHostsStage::prepare(&file, policy).unwrap();
            fs::write(stage.path(), b"a type one\nb type two\n").unwrap();
            if policy == HostKeyPolicy::Insecure {
                stage.commit().unwrap();
            }
        }
        assert!(!file.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let stage = KnownHostsStage::prepare(&file, HostKeyPolicy::AcceptNew).unwrap();
        fs::write(stage.path(), b"a type one\nb type two\n").unwrap();
        stage.commit().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"a type one\nb type two\n");
        drop(stage);
        fs::remove_dir_all(dir).unwrap();
    }
}
