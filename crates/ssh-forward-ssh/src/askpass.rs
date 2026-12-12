use std::path::{Path, PathBuf};

use crate::SshError;

pub(crate) struct AskpassScript {
    path: PathBuf,
}

impl AskpassScript {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for AskpassScript {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(windows)]
pub(crate) fn prepare(password: Option<&str>) -> Result<Option<AskpassScript>, SshError> {
    password.map(|_| create_script()).transpose()
}

#[cfg(not(windows))]
pub(crate) fn prepare(password: Option<&str>) -> Result<Option<AskpassScript>, SshError> {
    match password {
        None => Ok(None),
        Some(_) => Err(SshError::Start(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "password authentication is not implemented on non-Windows platforms",
        ))),
    }
}

#[cfg(windows)]
fn create_script() -> Result<AskpassScript, SshError> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time is after Unix epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!("ssh-forward-{}-{nonce}.cmd", std::process::id()));
    std::fs::write(
        &path,
        "@echo off\r\npowershell.exe -NoProfile -Command \"[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);[Console]::Out.Write($env:SSH_FORWARD_PASSWORD)\"\r\n",
    )
    .map_err(SshError::Start)?;
    Ok(AskpassScript { path })
}
