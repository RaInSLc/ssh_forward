//! Binary SFTP v3 over an SSH subsystem. Only paths and bounded chunks cross
//! this interface. No shell command is constructed from a file name.
mod process;
mod publish;
mod wire;

#[cfg(test)]
mod tests;

use std::{io, process::Command, sync::Arc, time::Duration};

use process::Pipe;
pub use process::Process;
pub use publish::publish_download;
pub use wire::Attributes;
use wire::{Reply, Request, invalid};

const WINDOW: usize = 16;
const CHUNK: usize = 32 * 1024;
pub const BLOCK: usize = WINDOW * CHUNK;
pub const MAX_ENTRIES: usize = 20_000;
const MAX_NAMES: usize = 8 * 1024 * 1024;
const TOO_MANY: &str = "远程目录超过 20,000 项，请输入更具体的路径";

pub struct Client {
    pipe: Pipe,
    next_id: u32,
}

#[derive(Debug)]
pub struct Handle(Vec<u8>);

impl Client {
    pub fn spawn(command: Command, timeout: Duration) -> io::Result<Self> {
        Ok(Self {
            pipe: Pipe::spawn(command, timeout)?,
            next_id: 1,
        })
    }

    pub fn process(&self) -> Arc<Process> {
        self.pipe.process.clone()
    }

    pub fn initialize(&mut self) -> io::Result<()> {
        // INIT is the only request using a version in place of a request ID.
        self.pipe.send(Request::new(1).frame(3))?;
        let (version, reply) = Reply::decode(self.pipe.receive()?)?;
        if reply.kind != 2 || version != 3 {
            return Err(io::Error::other("服务器未协商到 SFTP v3"));
        }
        Ok(())
    }

    fn batch(&mut self, requests: Vec<Request>) -> io::Result<Vec<Reply>> {
        let count = requests.len();
        if count == 0 || count > WINDOW {
            return Err(invalid());
        }
        let first = self.next_id;
        for request in requests {
            self.pipe.send(request.frame(self.next_id))?;
            self.next_id = self.next_id.wrapping_add(1);
        }
        // Drain the entire batch even if a server reports a per-file error.
        // Replies may legally arrive out of order.
        let mut replies: Vec<Option<Reply>> = (0..count).map(|_| None).collect();
        for _ in 0..count {
            let (id, reply) = Reply::decode(self.pipe.receive()?)?;
            if reply.disconnected() {
                self.pipe.process.stop();
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "SFTP 连接已断开",
                ));
            }
            let index = id.wrapping_sub(first) as usize;
            if index >= count || replies[index].is_some() {
                self.pipe.process.stop();
                return Err(invalid());
            }
            replies[index] = Some(reply);
        }
        Ok(replies.into_iter().flatten().collect())
    }

    fn request(&mut self, req: Request) -> io::Result<Reply> {
        self.batch(vec![req])?.pop().ok_or_else(invalid)
    }

    pub fn realpath(&mut self, path: &str) -> io::Result<String> {
        let mut reply = self.request(Request::new(16).string(path))?;
        reply.expect(104)?;
        if reply.int()? != 1 {
            return Err(invalid());
        }
        let name = reply.name()?;
        if !name.starts_with('/') {
            return Err(io::Error::other("服务器返回了非绝对路径"));
        }
        Ok(name)
    }

    fn handle(&mut self, req: Request) -> io::Result<Handle> {
        let mut reply = self.request(req)?;
        reply.expect(102)?;
        Ok(Handle(reply.bytes(256)?.to_vec()))
    }

    pub fn close(&mut self, handle: Handle) -> io::Result<()> {
        self.request(Request::new(4).string(handle.0))?.status()
    }

    pub fn list(&mut self, path: &str) -> io::Result<Vec<(String, Attributes)>> {
        let handle = self.handle(Request::new(11).string(path))?;
        let result = Self::collect_entries(|| self.request(Request::new(12).string(&handle.0)));
        let close = self.close(handle);
        let entries = result?;
        close?;
        Ok(entries)
    }

    fn collect_entries(
        mut next: impl FnMut() -> io::Result<Reply>,
    ) -> io::Result<Vec<(String, Attributes)>> {
        let mut entries = Vec::new();
        let mut names_size = 0;
        let mut seen = 0usize;
        loop {
            let mut reply = next()?;
            if reply.is_eof() {
                return Ok(entries);
            }
            reply.expect(104)?;
            let count = reply.int()? as usize;
            if count == 0 {
                return Err(invalid());
            }
            seen = seen.saturating_add(count);
            if seen > MAX_ENTRIES + 2 {
                return Err(io::Error::other(TOO_MANY));
            }
            for _ in 0..count {
                let name = reply.name()?;
                reply.bytes(wire::MAX_PACKET)?; // never parse the server's display string
                let attrs = reply.attrs()?;
                if name == "." || name == ".." {
                    continue;
                }
                names_size += name.len();
                if entries.len() >= MAX_ENTRIES {
                    return Err(io::Error::other(TOO_MANY));
                }
                if name.contains('/') || names_size > MAX_NAMES {
                    return Err(invalid());
                }
                entries.push((name, attrs));
            }
        }
    }

    pub fn lstat(&mut self, path: &str) -> io::Result<Attributes> {
        let mut reply = self.request(Request::new(7).string(path))?;
        reply.expect(105)?;
        reply.attrs()
    }

    pub fn mkdir(&mut self, path: &str) -> io::Result<()> {
        self.request(Request::new(14).string(path).int(0))?.status()
    }

    pub fn remove_file(&mut self, path: &str) -> io::Result<()> {
        self.request(Request::new(13).string(path))?.status()
    }

    pub fn remove_dir(&mut self, path: &str) -> io::Result<()> {
        self.request(Request::new(15).string(path))?.status()
    }

    pub fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        // Standard v3 RENAME must fail if to already exists. Do not use the
        // OpenSSH posix-rename extension, which deliberately replaces it.
        self.request(Request::new(18).string(from).string(to))?
            .status()
    }

    pub fn open_read(&mut self, path: &str) -> io::Result<Handle> {
        self.handle(Request::new(3).string(path).int(1).int(0))
    }

    pub fn create_new(&mut self, path: &str) -> io::Result<Handle> {
        // WRITE | CREAT | EXCL, permissions 0600.
        self.handle(
            Request::new(3)
                .string(path)
                .int(2 | 8 | 32)
                .int(4)
                .int(0o600),
        )
    }

    pub fn write(&mut self, handle: &Handle, offset: u64, data: &[u8]) -> io::Result<()> {
        if data.len() > BLOCK || offset.checked_add(data.len() as u64).is_none() {
            return Err(invalid());
        }
        let requests = data
            .chunks(CHUNK)
            .enumerate()
            .map(|(i, bytes)| {
                Request::new(6)
                    .string(&handle.0)
                    .offset(offset + (i * CHUNK) as u64)
                    .string(bytes)
            })
            .collect();
        for mut reply in self.batch(requests)? {
            reply.status()?;
        }
        Ok(())
    }

    /// Confirm the declared end, including offset zero, on the same open file.
    pub fn verify_eof(&mut self, handle: &Handle, offset: u64) -> io::Result<()> {
        let probe = Request::new(5).string(&handle.0).offset(offset).int(1);
        // A pipe closing mid-response must propagate before interpreting SFTP status.
        self.request(probe)?.verify_eof()
    }

    pub fn read(&mut self, handle: &Handle, offset: u64, data: &mut [u8]) -> io::Result<()> {
        if data.len() > BLOCK || offset.checked_add(data.len() as u64).is_none() {
            return Err(invalid());
        }
        let read = |position: u64, size: usize| {
            Request::new(5)
                .string(&handle.0)
                .offset(position)
                .int(size as u32)
        };
        let requests = data
            .chunks(CHUNK)
            .enumerate()
            .map(|(i, slice)| read(offset + (i * CHUNK) as u64, slice.len()))
            .collect();
        let replies = self.batch(requests)?;
        for (i, (mut reply, slice)) in replies.into_iter().zip(data.chunks_mut(CHUNK)).enumerate() {
            let mut filled = 0;
            loop {
                reply.expect(103)?;
                let bytes = reply.bytes(slice.len() - filled)?;
                if bytes.is_empty() {
                    return Err(invalid());
                }
                slice[filled..filled + bytes.len()].copy_from_slice(bytes);
                filled += bytes.len();
                if filled == slice.len() {
                    break;
                }
                // Servers can return a short read even before EOF.
                reply = self.request(read(
                    offset + (i * CHUNK + filled) as u64,
                    slice.len() - filled,
                ))?;
            }
        }
        Ok(())
    }
}
