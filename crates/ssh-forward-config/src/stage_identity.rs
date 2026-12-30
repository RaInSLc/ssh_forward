//! Ownership check shared by the OpenSSH scratch file and the actual commit file.
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    GetFileInformationByHandle,
};

fn changed() -> io::Error {
    io::Error::other("临时文件已变化或无法核实归属")
}

/// Compare the handle retained since creation with the handle opened at the current
/// path. Callers must keep the verified file open through the operation.
pub fn verify_stage(path: &Path, owner: &File, current: &File) -> io::Result<()> {
    let actual = identity(current)?;
    if identity(owner)? != actual {
        return Err(changed());
    }
    verify_directory_entry(path, actual.1)
}

fn identity(file: &File) -> io::Result<(u32, u64, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file remains open and the output is a writable struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let index = pair(info.nFileIndexHigh, info.nFileIndexLow);
    let time = info.ftCreationTime;
    let created = pair(time.dwHighDateTime, time.dwLowDateTime);
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || info.nNumberOfLinks != 1
        || matches!(index, 0 | u64::MAX)
        || created == 0
    {
        return Err(changed());
    }
    Ok((info.dwVolumeSerialNumber, index, created))
}

// SMB servers can report one link on every handle even when two names
// address the same file. Ask the parent for file IDs without opening any
// siblings, while the stage itself remains exclusively held.
fn verify_directory_entry(path: &Path, index: u64) -> io::Result<()> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FileIdBothDirectoryInfo,
        FileIdBothDirectoryRestartInfo, GetDriveTypeW, GetFileInformationByHandleEx,
    };

    let absolute = std::path::absolute(path)?;
    if let Some(Component::Prefix(prefix)) = absolute.components().next()
        && let Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) = prefix.kind()
    {
        let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
        const DRIVE_FIXED: u32 = 3;
        // SAFETY: drive is a NUL-terminated UTF-16 drive root.
        if unsafe { GetDriveTypeW(drive.as_ptr()) } == DRIVE_FIXED {
            return Ok(());
        }
    }

    let directory = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(absolute.parent().ok_or_else(changed)?)?;
    #[repr(align(8))]
    struct Page([u8; 64 * 1024]);
    let mut page = Page([0; 64 * 1024]);
    let mut class = FileIdBothDirectoryRestartInfo;
    let mut found = false;
    loop {
        // SAFETY: the directory handle is live and the aligned output
        // buffer remains valid for the supplied size.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                page.0.as_mut_ptr().cast(),
                page.0.len() as u32,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES as i32)
            {
                return if found { Ok(()) } else { Err(changed()) };
            }
            return Err(err);
        }
        verify_page(&page.0, index, &mut found)?;
        class = FileIdBothDirectoryInfo;
    }
}

fn verify_page(mut page: &[u8], index: u64, found: &mut bool) -> io::Result<()> {
    use std::mem::offset_of;
    use windows_sys::Win32::Storage::FileSystem::FILE_ID_BOTH_DIR_INFO;
    const ID: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileId);
    const NAME: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    const LENGTH: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength);
    loop {
        if page.len() < NAME {
            return Err(changed());
        }
        let next = u32::from_ne_bytes(page[..4].try_into().unwrap()) as usize;
        let len = u32::from_ne_bytes(page[LENGTH..LENGTH + 4].try_into().unwrap()) as usize;
        let end = if next == 0 { page.len() } else { next };
        if end > page.len() || end < NAME || len > end - NAME || len == 0 || !len.is_multiple_of(2)
        {
            return Err(changed());
        }
        if u64::from_ne_bytes(page[ID..ID + 8].try_into().unwrap()) == index {
            if *found {
                return Err(changed());
            }
            *found = true;
        }
        if next == 0 {
            return Ok(());
        }
        page = &page[next..];
    }
}
