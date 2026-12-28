//! Count the SSH byte stream independently of file I/O and application sockets.
//! Only numeric counters and transport metadata are shared within the Windows session.
use std::{
    io::{self, Read, Write},
    os::windows::io::{FromRawHandle, OwnedHandle},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE},
    System::Memory::{
        CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
        OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
    },
};

#[path = "direct_meter.rs"]
mod direct;
#[path = "jump_pipe.rs"]
mod pipe;
pub use direct::DirectTransport;
pub(super) use direct::{DIRECT, Monitoring, prepare_forward, run_direct};

pub(super) const ENV: &str = "SSH_FORWARD_JUMP_COUNTERS";

#[repr(C)]
struct Counters {
    ready: AtomicU64,
    sent: AtomicU64,
    received: AtomicU64,
    direct_pid: AtomicU64,
    path: AtomicU64,
    path_tick: AtomicU64,
    requested: AtomicU64,
}

pub(super) struct Meter {
    _handle: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: the view is valid until Drop, independent of the creating thread.
// Both processes access the aligned counters exclusively via atomic operations.
unsafe impl Send for Meter {}
unsafe impl Sync for Meter {}

impl Drop for Meter {
    fn drop(&mut self) {
        // SAFETY: this is the exact address mapped once by Self::mapping.
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

impl Meter {
    fn mapping(id: uuid::Uuid, create: bool) -> Option<Self> {
        let name: Vec<u16> = format!("Local\\ssh-forward-{}\0", id.simple())
            .encode_utf16()
            .collect();
        let size = size_of::<Counters>();
        // SAFETY: the name is terminated and the mapping is page-file backed.
        // Handles are non-inheritable. The helper opens only this random name.
        unsafe {
            let raw = if create {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    0,
                    size as u32,
                    name.as_ptr(),
                )
            } else {
                OpenFileMappingW(FILE_MAP_WRITE, 0, name.as_ptr())
            };
            if raw.is_null() {
                return None;
            }
            let exists = create && GetLastError() == ERROR_ALREADY_EXISTS;
            let handle = OwnedHandle::from_raw_handle(raw);
            if exists {
                return None;
            }
            let view = MapViewOfFile(raw, FILE_MAP_WRITE, 0, 0, size);
            if view.Value.is_null() {
                return None;
            }
            Some(Self {
                _handle: handle,
                view,
            })
        }
    }

    fn counters(&self) -> &Counters {
        // SAFETY: page alignment suffices for AtomicU64. A newly created mapping
        // starts zeroed and all bit patterns of the atomics are valid.
        unsafe { &*self.view.Value.cast::<Counters>() }
    }

    pub(super) fn prepare(command: &mut Command) -> Option<Self> {
        let id = uuid::Uuid::new_v4();
        let meter = Self::mapping(id, true)?;
        command.env(ENV, id.to_string());
        Some(meter)
    }

    pub(super) fn from_environment() -> Option<Self> {
        let id = std::env::var(ENV).ok()?.parse().ok()?;
        Self::mapping(id, false)
    }

    pub(super) fn totals(&self) -> Option<(u64, u64)> {
        let c = self.counters();
        if c.ready.load(Ordering::Acquire) == 0 {
            return None;
        }
        Some((
            c.sent.load(Ordering::Relaxed),
            c.received.load(Ordering::Relaxed),
        ))
    }

    /// The helper is a dedicated, short-lived process. Its upload thread may
    /// still be waiting on stdin when the peer exits. Never block exit joining it.
    pub(super) fn run(self, command: &mut Command) -> io::Result<i32> {
        let meter = Arc::new(self);
        let upload = Arc::clone(&meter);
        let (Ok((input, reader)), Ok((output, writer))) = (pipe::pair(true), pipe::pair(false))
        else {
            // Counting is optional. Keep the inherited byte stream if setup is unavailable.
            return Ok(command.status()?.code().unwrap_or(255));
        };
        let mut child = command.stdin(reader).stdout(writer).spawn()?;
        // Command retains copies of explicitly provided handles, which would mask EOF.
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let writer = std::thread::Builder::new()
            .name("jump-upload".into())
            .spawn(move || {
                // EOF closes only the input half. Keep draining the remote reply.
                let _ = pump(pipe::Stream(io::stdin()), input, &upload.counters().sent);
            });
        if let Err(error) = writer {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        meter.counters().ready.store(1, Ordering::Release);
        if let Err(error) = pump(
            output,
            pipe::Stream(io::stdout()),
            &meter.counters().received,
        ) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(child.wait()?.code().unwrap_or(255))
    }
}

fn pump(mut source: impl Read, mut dest: impl Write, counter: &AtomicU64) -> io::Result<()> {
    let mut data = [0_u8; 32 * 1024];
    loop {
        let len = match source.read(&mut data) {
            Ok(0) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        dest.write_all(&data[..len])?;
        dest.flush()?;
        counter.fetch_add(len as u64, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_independent_views_preserve_and_count_binary_bytes() {
        let id = uuid::Uuid::new_v4();
        let reader = Meter::mapping(id, true).unwrap();
        assert!(Meter::mapping(id, true).is_none());
        let helper = Meter::mapping(id, false).unwrap();
        assert_eq!(reader.totals(), None);
        helper.counters().ready.store(1, Ordering::Release);
        assert_eq!(reader.totals(), Some((0, 0)));
        let source = (0..=255u8).cycle().take(130_217).collect::<Vec<_>>();
        let mut dest = Vec::new();
        pump(source.as_slice(), &mut dest, &helper.counters().sent).unwrap();
        assert_eq!(dest, source);
        pump(&b"reply"[..], io::sink(), &helper.counters().received).unwrap();
        assert_eq!(reader.totals(), Some((130_217, 5)));
        drop(helper);
        drop(reader);
        assert!(Meter::mapping(id, false).is_none());
    }

    #[test]
    fn no_count_for_failed_writes() {
        let mut full = [0u8; 0];
        let value = AtomicU64::new(0);
        assert!(pump(&b"data"[..], &mut full[..], &value).is_err());
        assert_eq!(value.load(Ordering::Relaxed), 0);
    }
}
