//! Framing for SFTP v3 (draft-ietf-secsh-filexfer-02).
//! All integers are network byte order. Never allocate from an unchecked peer length.
use std::io::{self, Read};

pub(super) const MAX_PACKET: usize = 4 * 1024 * 1024;
pub(super) const MAX_NAME: usize = 32 * 1024;
pub(super) const FXP_STATUS: u8 = 101;

pub(super) fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "服务器返回了无效的 SFTP 数据")
}

pub(super) fn packet(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut size = [0; 4];
    reader.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    if !(5..=MAX_PACKET).contains(&len) {
        return Err(invalid());
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub(super) struct Request(Vec<u8>);

impl Request {
    pub fn new(kind: u8) -> Self {
        let mut bytes = vec![0; 9];
        bytes[4] = kind;
        Self(bytes)
    }

    pub fn int(mut self, n: u32) -> Self {
        self.0.extend(n.to_be_bytes());
        self
    }

    pub fn offset(mut self, n: u64) -> Self {
        self.0.extend(n.to_be_bytes());
        self
    }

    pub fn string(mut self, value: impl AsRef<[u8]>) -> Self {
        let bytes = value.as_ref();
        self = self.int(bytes.len() as u32);
        self.0.extend_from_slice(bytes);
        self
    }

    pub fn frame(mut self, id: u32) -> Vec<u8> {
        let len = self.0.len() as u32 - 4;
        self.0[..4].copy_from_slice(&len.to_be_bytes());
        self.0[5..9].copy_from_slice(&id.to_be_bytes());
        self.0
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attributes {
    pub size: Option<u64>,
    pub mode: Option<u32>,
    pub mtime: Option<u32>,
}

pub(super) struct Reply {
    pub kind: u8,
    body: Vec<u8>,
    position: usize,
}

impl Reply {
    pub fn decode(bytes: Vec<u8>) -> io::Result<(u32, Self)> {
        let mut reply = Reply {
            kind: *bytes.first().ok_or_else(invalid)?,
            body: bytes,
            position: 1,
        };
        Ok((reply.int()?, reply))
    }

    fn take(&mut self, len: usize) -> io::Result<&[u8]> {
        let next = self.position.checked_add(len).ok_or_else(invalid)?;
        let bytes = self.body.get(self.position..next).ok_or_else(invalid)?;
        self.position = next;
        Ok(bytes)
    }

    pub fn int(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    pub fn bytes(&mut self, max: usize) -> io::Result<&[u8]> {
        let len = self.int()? as usize;
        if len > max {
            return Err(invalid());
        }
        self.take(len)
    }

    pub fn name(&mut self) -> io::Result<String> {
        let data = self.bytes(MAX_NAME)?;
        if data.is_empty() || data.contains(&0) {
            return Err(invalid());
        }
        String::from_utf8(data.to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "目录包含非 UTF-8 文件名"))
    }

    pub fn attrs(&mut self) -> io::Result<Attributes> {
        let flags = self.int()?;
        if flags & !0x8000_000f != 0 {
            return Err(invalid());
        }
        let mut attrs = Attributes::default();
        if flags & 1 != 0 {
            attrs.size = Some(u64::from_be_bytes(self.take(8)?.try_into().unwrap()));
        }
        if flags & 2 != 0 {
            self.take(8)?; // uid / gid
        }
        if flags & 4 != 0 {
            attrs.mode = Some(self.int()?);
        }
        if flags & 8 != 0 {
            self.take(4)?; // atime
            attrs.mtime = Some(self.int()?);
        }
        if flags & 0x8000_0000 != 0 {
            let count = self.int()?;
            if count > 1024 {
                return Err(invalid());
            }
            for _ in 0..count {
                self.bytes(MAX_NAME)?;
                self.bytes(MAX_PACKET)?;
            }
        }
        Ok(attrs)
    }

    pub fn is_eof(&self) -> bool {
        self.kind == FXP_STATUS && matches!(self.body.get(5..9), Some([0, 0, 0, 1]))
    }

    pub fn verify_eof(&mut self) -> io::Result<()> {
        if self.is_eof() {
            return Ok(());
        }
        self.expect(103)?;
        if self.bytes(1)?.is_empty() {
            return Err(invalid());
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "远程文件内容与声明大小不一致，末尾仍有数据",
        ))
    }

    pub fn disconnected(&self) -> bool {
        self.kind == FXP_STATUS && matches!(self.body.get(5..9), Some([0, 0, 0, 6 | 7]))
    }

    pub fn status(&mut self) -> io::Result<()> {
        if self.kind != FXP_STATUS {
            return Err(invalid());
        }
        use io::ErrorKind::*;
        let (kind, message) = match self.int()? {
            0 => return Ok(()),
            1 => (UnexpectedEof, "已到文件或目录末尾"),
            2 => (NotFound, "远程文件或目录不存在"),
            3 => (PermissionDenied, "远程权限不足，请检查目录读写权限"),
            4 => (
                Other,
                "服务器拒绝操作，请检查同名文件、路径、权限和剩余空间",
            ),
            5 => (InvalidData, "服务器无法识别 SFTP 请求"),
            6 | 7 => (NotConnected, "SFTP 连接已断开"),
            8 => (Unsupported, "服务器不支持此项 SFTP 操作"),
            _ => (Other, "远程 SFTP 操作失败"),
        };
        Err(io::Error::new(kind, message))
    }

    pub fn expect(&mut self, kind: u8) -> io::Result<()> {
        if self.kind == kind {
            return Ok(());
        }
        if self.kind == FXP_STATUS {
            self.status()?;
        }
        Err(invalid())
    }
}
