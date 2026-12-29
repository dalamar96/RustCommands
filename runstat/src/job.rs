//! Measures a process and everything it starts by putting it in a job object.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::ptr::null;
use std::time::Duration;

pub const CREATE_SUSPENDED: u32 = 4;

type RawHandle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn QueryInformationJobObject(job: RawHandle, class: i32, info: *mut c_void, size: u32, needed: *mut u32) -> i32;
    fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    fn NtResumeProcess(process: RawHandle) -> i32;
}

pub struct Usage {
    pub user: Duration,
    pub kernel: Duration,
    pub peak_memory: u64,
    pub read_count: u64,
    pub read_bytes: u64,
    pub write_count: u64,
    pub written_bytes: u64,
    pub processes: u32,
    pub still_running: u32,
}

pub struct Job(OwnedHandle);

impl Job {
    pub fn new() -> io::Result<Self> {
        // SAFETY: both arguments may be null; a returned handle is ours.
        unsafe {
            let handle = CreateJobObjectW(null(), null());
            if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Job(OwnedHandle::from_raw_handle(handle))) }
        }
    }

    /// Takes in a process that was created suspended, then lets it run, so
    /// that nothing it does is missed.
    pub fn adopt_and_resume(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both handles are open.
        unsafe {
            if AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
            if NtResumeProcess(child.as_raw_handle()) < 0 {
                return Err(io::Error::other("Windows did not let it start"));
            }
        }
        Ok(())
    }

    fn query<const N: usize>(&self, class: i32) -> io::Result<[u64; N]> {
        let mut info = [0u64; N];
        let size = size_of_val(&info) as u32;
        // SAFETY: the size is that of the buffer.
        let ok = unsafe {
            QueryInformationJobObject(self.0.as_raw_handle(), class, info.as_mut_ptr().cast(), size, std::ptr::null_mut())
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(info) }
    }

    pub fn usage(&self) -> io::Result<Usage> {
        const BASIC_AND_IO_ACCOUNTING: i32 = 8;
        const EXTENDED_LIMITS: i32 = 9;
        // Both structures consist of 64-bit fields and pairs of 32-bit ones.
        let accounting = self.query::<12>(BASIC_AND_IO_ACCOUNTING)?;
        let limits = self.query::<18>(EXTENDED_LIMITS)?;
        let time = |ticks: u64| Duration::from_nanos(ticks * 100);
        Ok(Usage {
            user: time(accounting[0]),
            kernel: time(accounting[1]),
            processes: (accounting[4] >> 32) as u32,
            still_running: accounting[5] as u32,
            read_count: accounting[6],
            write_count: accounting[7],
            read_bytes: accounting[9],
            written_bytes: accounting[10],
            peak_memory: limits[17],
        })
    }
}

/// Lets Ctrl+C reach only the measured program, so the report still appears.
pub fn keep_running_on_ctrl_c() {
    unsafe extern "system" fn handled(_event: u32) -> i32 {
        1
    }
    // SAFETY: the handler is a plain function that is always valid.
    unsafe { SetConsoleCtrlHandler(Some(handled), 1) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    #[test]
    fn measures_child_processes() {
        let job = Job::new().unwrap();
        let mut child =
            Command::new("cmd").args(["/c", "cmd /c exit 7"]).creation_flags(CREATE_SUSPENDED).spawn().unwrap();
        job.adopt_and_resume(&child).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(7));
        let usage = job.usage().unwrap();
        assert!(usage.processes >= 2);
        assert!(usage.peak_memory > 100_000, "{}", usage.peak_memory);
    }
}
