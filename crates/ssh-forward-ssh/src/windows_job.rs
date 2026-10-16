use std::{io, os::windows::io::AsRawHandle, sync::OnceLock};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    },
};

struct SafeJob(HANDLE);

unsafe impl Send for SafeJob {}
unsafe impl Sync for SafeJob {}

impl Drop for SafeJob {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

static GLOBAL_JOB: OnceLock<Result<SafeJob, JobError>> = OnceLock::new();

#[derive(Clone, Copy)]
struct JobError {
    code: i32,
    operation: &'static str,
}

impl JobError {
    fn last(operation: &'static str) -> Self {
        Self {
            code: io::Error::last_os_error().raw_os_error().unwrap_or(1),
            operation,
        }
    }

    fn into_io(self) -> io::Error {
        let source = io::Error::from_raw_os_error(self.code);
        io::Error::new(
            source.kind(),
            format!("{} failed: {source}", self.operation),
        )
    }
}

fn create_job() -> Result<SafeJob, JobError> {
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(JobError::last("CreateJobObjectW"));
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            let error = JobError::last("SetInformationJobObject");
            CloseHandle(handle);
            return Err(error);
        }
        Ok(SafeJob(handle))
    }
}

pub(crate) fn assign_to_job(child: &std::process::Child) -> io::Result<()> {
    let job = GLOBAL_JOB.get_or_init(create_job);
    let job = job.as_ref().map_err(|error| error.into_io())?;
    let assigned = unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) };
    if assigned == 0 {
        return Err(JobError::last("AssignProcessToJobObject").into_io());
    }
    Ok(())
}
