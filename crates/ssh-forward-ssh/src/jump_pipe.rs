//! Windows OpenSSH needs overlapped pipe ends for its asynchronous stdio loop.
//! Each end facing this process is synchronous, except the pair inherited
//! from the outer OpenSSH process. Never use buffered text IO on SSH data.
use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, ERROR_IO_PENDING, HANDLE},
    Storage::FileSystem::{ReadFile, WriteFile},
    System::IO::{GetOverlappedResult, OVERLAPPED},
};

pub(super) fn pair(to_ssh: bool) -> io::Result<(File, File)> {
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND,
            PIPE_ACCESS_OUTBOUND, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
        },
        System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS},
    };
    let name = format!(r"\\.\pipe\ssh-forward-{}", uuid::Uuid::new_v4());
    let path: Vec<_> = name.encode_utf16().chain([0]).collect();
    let access = if to_ssh {
        PIPE_ACCESS_OUTBOUND
    } else {
        PIPE_ACCESS_INBOUND
    };
    // SAFETY: the name is terminated. One local byte-stream instance, with the
    // default security descriptor and non-inheritable handles.
    let raw = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            access | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            std::ptr::null(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the checked server handle is owned only by this File.
    let server = unsafe { File::from_raw_handle(raw) };
    let client = OpenOptions::new()
        .read(to_ssh)
        .write(!to_ssh)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
        .open(name)?;
    Ok((server, client))
}

/// Each handle has exactly one dedicated pump with at most one pending request.
/// Wait for completion before any buffer or OVERLAPPED can leave its scope.
pub(super) struct Stream<T>(pub(super) T);

fn transfer(
    handle: HANDLE,
    start: impl FnOnce(*mut u32, *mut OVERLAPPED) -> i32,
) -> io::Result<usize> {
    let mut operation = OVERLAPPED::default();
    let mut bytes = 0;
    if start(&mut bytes, &mut operation) == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(error);
        }
        // SAFETY: this is the same handle, request and writable result buffer
        // used by start. The call waits synchronously for the only pending operation.
        if unsafe { GetOverlappedResult(handle, &operation, &mut bytes, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(bytes as usize)
}

impl<T: AsRawHandle> Read for Stream<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let handle = self.0.as_raw_handle();
        let size = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: transfer waits for completion while the borrowed buffer is live.
        match transfer(handle, |bytes, op| unsafe {
            ReadFile(handle, buf.as_mut_ptr(), size, bytes, op)
        }) {
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            result => result,
        }
    }
}

impl<T: AsRawHandle> Write for Stream<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let handle = self.0.as_raw_handle();
        let size = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: transfer waits for completion while the borrowed buffer is live.
        transfer(handle, |bytes, op| unsafe {
            WriteFile(handle, buf.as_ptr(), size, bytes, op)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_directions_handle_backpressure_and_eof() {
        for to_ssh in [true, false] {
            let (mut server, client) = pair(to_ssh).unwrap();
            let mut peer = Stream(client);
            let data: Vec<u8> = (0..=255).cycle().take(1024 * 1024 + 71).collect();
            let expected = data.clone();
            let mut received = Vec::new();
            if to_ssh {
                let send = std::thread::spawn(move || server.write_all(&data));
                peer.read_to_end(&mut received).unwrap();
                send.join().unwrap().unwrap();
            } else {
                let send = std::thread::spawn(move || peer.write_all(&data));
                server.read_to_end(&mut received).unwrap();
                send.join().unwrap().unwrap();
            }
            assert_eq!(received.len(), expected.len());
            assert!(received == expected);
        }
    }
}
