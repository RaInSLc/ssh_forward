use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use uuid::Uuid;

use super::{directory, session::Session};

pub(super) const CHANGED: &str = "源文件已变化，请刷新目录后重试";
pub(super) const CANCELLED: &str = "传输已取消";

#[derive(Debug, Serialize)]
pub(crate) struct Failure {
    pub code: &'static str,
    pub message: String,
    pub disconnected: bool,
    pub temporary: Option<String>,
    pub receipt: Option<String>,
}

// A share may return a transport error after a successful operation. An
// unknown OS status must not authorize rollback or an unverified second write.
pub(super) fn local_outcome_unknown(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    !matches!(
        error.kind(),
        AlreadyExists
            | PermissionDenied
            | InvalidInput
            | InvalidFilename
            | NotADirectory
            | IsADirectory
            | DirectoryNotEmpty
            | ReadOnlyFilesystem
            | CrossesDevices
            | Unsupported
            | StorageFull
            | QuotaExceeded
            | FileTooLarge
            | ResourceBusy
    )
}

impl Failure {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            disconnected: false,
            temporary: None,
            receipt: None,
        }
    }

    pub fn offline(mut self) -> Self {
        self.disconnected = true;
        self
    }

    pub fn saved(receipt: String, message: String) -> Self {
        let mut failure = Self::new("uncertain", format!("目标已保存，内容待核对。{message}"));
        failure.receipt = Some(receipt);
        failure
    }

    pub fn local_publish(error: io::Error, receipt: String) -> Self {
        if error.kind() == io::ErrorKind::AlreadyExists {
            return directory::COLLISION.into();
        }
        if !local_outcome_unknown(&error) {
            return format!("本地保存失败（{error}）").into();
        }
        let mut failure = Self::new(
            "uncertain",
            format!("无法确认本地改名是否成功，请检查接收目录并核对目标（{error}）"),
        );
        failure.receipt = Some(receipt);
        failure
    }

    pub fn uncertain(receipt: String) -> Self {
        let mut failure = Self::new("uncertain", "未收到远程改名回执，需核对目标");
        failure.receipt = Some(receipt);
        failure.offline()
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        let code = match message.as_str() {
            CHANGED => "changed",
            CANCELLED => "cancelled",
            _ => "failed",
        };
        Self::new(code, message)
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Progress {
    id: Uuid,
    scanning: bool,
    phase: &'static str,
    bytes: u64,
    total: u64,
    items: usize,
    finished: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    temporary: Option<String>,
}

pub(super) struct Job {
    pub id: Uuid,
    progress: Mutex<Progress>,
    cancelled: AtomicBool,
    checked: Mutex<Instant>,
}

impl Job {
    pub fn new(id: Uuid) -> Self {
        Self {
            id,
            progress: Mutex::new(Progress {
                id,
                scanning: true,
                phase: "scanning",
                bytes: 0,
                total: 0,
                items: 0,
                finished: 0,
                temporary: None,
            }),
            cancelled: AtomicBool::new(false),
            checked: Mutex::new(Instant::now()),
        }
    }

    pub fn cancel(&self) -> bool {
        let Ok(progress) = self.progress.lock() else {
            return false;
        };
        if matches!(progress.phase, "publishing" | "finalizing") {
            return false;
        }
        self.cancelled.store(true, Ordering::Release);
        true
    }

    // Start the irreversible operation and close the cancel window under
    // the same lock, even if the UI has not received its next status poll.
    pub fn start_publish(&self) -> Result<(), String> {
        let mut progress = self.progress.lock().map_err(|_| "进度不可用")?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        progress.phase = "publishing";
        progress.scanning = false;
        Ok(())
    }

    pub fn unconfirmed_cleanup(&self, name: &str) -> Result<(), String> {
        self.update(|progress| progress.temporary = Some(name.to_owned()))
    }

    pub fn progress(&self) -> Result<Progress, String> {
        self.progress
            .lock()
            .map(|v| v.clone())
            .map_err(|_| "进度不可用".into())
    }

    fn update(&self, f: impl FnOnce(&mut Progress)) -> Result<(), String> {
        let mut progress = self.progress.lock().map_err(|_| "进度不可用")?;
        f(&mut progress);
        Ok(())
    }

    pub fn phase(&self, phase: &'static str) -> Result<(), String> {
        self.update(|p| {
            p.phase = phase;
            p.scanning = phase == "scanning";
        })
    }

    pub fn scan(&self, count: usize, total: u64) -> Result<(), String> {
        self.update(|p| {
            p.items = count;
            p.total = total;
        })
    }

    pub fn advance(&self, bytes: u64) -> Result<(), String> {
        self.update(|p| p.bytes += bytes)
    }

    pub fn finish_item(&self) -> Result<(), String> {
        self.update(|p| p.finished += 1)
    }

    pub fn check(&self, session: &Session) -> Result<(), String> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        let mut last = self.checked.lock().map_err(|_| "无法检查会话")?;
        if last.elapsed() >= Duration::from_secs(2) {
            session.verify()?;
            *last = Instant::now();
        }
        session.current()
    }
}
