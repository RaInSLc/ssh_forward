use std::{
    io,
    os::windows::{io::AsRawHandle, process::CommandExt},
};

use windows_sys::Win32::System::{
    Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    },
    Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    },
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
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

/// Owns one process tree. Closing the guard terminates its assigned processes.
/// Use `spawn` to assign the process before its initial thread can execute.
pub struct ScopedProcessJob {
    _job: SafeJob,
}

impl ScopedProcessJob {
    pub fn spawn(command: &mut std::process::Command) -> io::Result<(std::process::Child, Self)> {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let result = Self::assign(&child).and_then(|job| {
            resume_initial_thread(child.id())?;
            Ok(job)
        });
        match result {
            Ok(job) => Ok((child, job)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    /// Query only the process tree assigned before this forward was resumed.
    pub(crate) fn process_ids(&self) -> io::Result<Vec<u32>> {
        #[repr(C)]
        struct ProcessList {
            assigned: u32,
            count: u32,
            ids: [usize; 64],
        }
        let mut list = ProcessList {
            assigned: 0,
            count: 0,
            ids: [0; 64],
        };
        // SAFETY: ProcessList has the JOBOBJECT_BASIC_PROCESS_ID_LIST header followed by
        // 64 pointer-sized entries. The job and the output buffer outlive the call.
        let result = unsafe {
            QueryInformationJobObject(
                self._job.0,
                JobObjectBasicProcessIdList,
                std::ptr::from_mut(&mut list).cast(),
                std::mem::size_of::<ProcessList>() as u32,
                std::ptr::null_mut(),
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        let ids = list
            .ids
            .get(..list.count as usize)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(ids
            .iter()
            .filter_map(|id| u32::try_from(*id).ok())
            .filter(|id| *id != 0)
            .collect())
    }

    fn assign(child: &std::process::Child) -> io::Result<Self> {
        let job = create_job().map_err(JobError::into_io)?;
        // SAFETY: both handles remain valid throughout the assignment call.
        if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) } == 0 {
            return Err(JobError::last("AssignProcessToJobObject").into_io());
        }
        Ok(Self { _job: job })
    }
}

fn resume_initial_thread(process_id: u32) -> io::Result<()> {
    // SAFETY: snapshot and thread handles are checked, closed exactly once, and
    // THREADENTRY32 is initialized with the size required by the ToolHelp API.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut found = Thread32First(snapshot, &mut entry);
        let mut result = Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Suspended initial thread not found",
        ));
        while found != 0 {
            if entry.th32OwnerProcessID == process_id {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    result = Err(io::Error::last_os_error());
                } else {
                    let previous = ResumeThread(thread);
                    result = if previous == u32::MAX {
                        Err(io::Error::last_os_error())
                    } else if previous != 1 {
                        Err(io::Error::other("Unexpected initial thread suspend count"))
                    } else {
                        Ok(())
                    };
                    CloseHandle(thread);
                }
                break;
            }
            found = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        result
    }
}
