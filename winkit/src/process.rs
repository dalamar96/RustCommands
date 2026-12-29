//! Looks up and stops processes.

use crate::console::{confirm, Paint};
use std::collections::HashMap;
use std::ffi::{c_void, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null;

const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_VM_READ: u32 = 0x0010;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

type RawHandle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn CloseHandle(handle: RawHandle) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
    fn TerminateProcess(process: RawHandle, code: u32) -> i32;
    fn IsProcessCritical(process: RawHandle, critical: *mut i32) -> i32;
    fn QueryFullProcessImageNameW(process: RawHandle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn GetProcessTimes(process: RawHandle, created: *mut u64, exited: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetSystemTimeAsFileTime(time: *mut u64);
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> RawHandle;
    fn Process32FirstW(snapshot: RawHandle, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: RawHandle, entry: *mut ProcessEntry) -> i32;
    fn ReadProcessMemory(process: RawHandle, address: usize, buffer: *mut c_void, size: usize, read: *mut usize) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
    fn GetTokenInformation(token: RawHandle, class: i32, info: *mut c_void, size: u32, needed: *mut u32) -> i32;
    fn LookupAccountSidW(
        system: *const u16,
        sid: *const c_void,
        name: *mut u16,
        name_size: *mut u32,
        domain: *mut u16,
        domain_size: *mut u32,
        kind: *mut i32,
    ) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(process: RawHandle, class: i32, info: *mut c_void, size: u32, needed: *mut u32) -> i32;
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    name: [u16; 260],
}

/// Closes the wrapped handle when dropped.
struct Handle(RawHandle);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by this value.
        unsafe { CloseHandle(self.0) };
    }
}

fn open(pid: u32, access: u32) -> io::Result<Handle> {
    // SAFETY: no pointers are involved.
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Handle(handle)) }
}

/// What can be found out about a process. Without administrator rights, the
/// optional parts are missing for system services and other users' programs.
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub path: Option<PathBuf>,
    pub user: Option<String>,
    /// Start time in 100 ns units; tells apart processes that reuse a PID.
    created: Option<u64>,
}

/// The names of all running processes by PID.
pub fn names() -> HashMap<u32, String> {
    const TH32CS_SNAPPROCESS: u32 = 2;
    let mut names = HashMap::new();
    // SAFETY: `entry` has the size it states and outlives the calls; the
    // all-zero bit pattern is valid for it.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot as isize == -1 {
            return names;
        }
        let snapshot = Handle(snapshot);
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        while more != 0 {
            let length = entry.name.iter().position(|&c| c == 0).unwrap_or(entry.name.len());
            names.insert(entry.pid, String::from_utf16_lossy(&entry.name[..length]));
            more = Process32NextW(snapshot.0, &mut entry);
        }
    }
    names
}

impl Process {
    pub fn new(pid: u32, names: &HashMap<u32, String>) -> Self {
        let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok();
        let handle = handle.as_ref();
        Process {
            pid,
            name: match pid {
                0 => "(no longer running)".into(),
                4 => "System (Windows itself)".into(),
                _ => names.get(&pid).cloned().unwrap_or_else(|| "(unknown)".into()),
            },
            path: handle.and_then(path_of),
            user: handle.and_then(user_of),
            created: handle.and_then(created_at),
        }
    }

    /// For example "node.exe  pid 1234  PC\me  started 2 h ago".
    pub fn summary(&self, paint: Paint) -> String {
        let mut text = format!("{}  pid {}", paint.bold(&self.name), self.pid);
        if let Some(user) = &self.user {
            text += &format!("  {user}");
        }
        if let Some(created) = self.created {
            let mut now = 0;
            // SAFETY: FILETIME is a 64-bit value in two halves, low one first.
            unsafe { GetSystemTimeAsFileTime(&mut now) };
            text += &format!("  started {} ago", age(now.saturating_sub(created) / 10_000_000));
        }
        text
    }

    /// Ends the process, provided it is still the one that was looked up.
    fn stop(&self) -> Result<(), String> {
        let handle = open(self.pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION)
            .map_err(|e| format!("{e} (an administrator terminal may help)"))?;
        if self.created.is_none() || created_at(&handle) != self.created {
            return Err("it has already ended".into());
        }
        let mut critical = 0;
        // SAFETY: the handle is open and `critical` outlives the call.
        if unsafe { IsProcessCritical(handle.0, &mut critical) } == 0 || critical != 0 {
            return Err("Windows would crash without it".into());
        }
        // SAFETY: the handle is open.
        if unsafe { TerminateProcess(handle.0, 1) } == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}

/// Stops processes after asking about each, or without asking if `yes`.
/// Returns whether all of them were stopped.
pub fn stop_all(processes: &[Process], yes: bool) -> bool {
    let mut all = true;
    for process in processes {
        let title = format!("{} (pid {})", process.name, process.pid);
        if process.pid <= 4 || process.pid == std::process::id() {
            eprintln!("Not stopping {title}: it cannot be stopped this way.");
            all = false;
        } else if !yes && !confirm(&format!("Stop {title}? Unsaved work in it is lost.")) {
            all = false;
        } else if let Err(reason) = process.stop() {
            eprintln!("Could not stop {title}: {reason}.");
            all = false;
        } else {
            eprintln!("Stopped {title}.");
        }
    }
    all
}

fn age(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..86400 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86400),
    }
}

fn path_of(process: &Handle) -> Option<PathBuf> {
    let mut name = vec![0u16; 32768];
    let mut size = name.len() as u32;
    // SAFETY: `size` is the capacity of `name`.
    let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, name.as_mut_ptr(), &mut size) };
    (ok != 0).then(|| OsString::from_wide(&name[..size as usize]).into())
}

fn created_at(process: &Handle) -> Option<u64> {
    let mut times = [0u64; 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: FILETIME is a 64-bit value in two halves, low one first.
    let ok = unsafe { GetProcessTimes(process.0, created, exited, kernel, user) };
    (ok != 0).then_some(times[0])
}

fn user_of(process: &Handle) -> Option<String> {
    const TOKEN_QUERY: u32 = 8;
    const TOKEN_USER: i32 = 1;
    let mut token = std::ptr::null_mut();
    let mut info = [0u64; 32]; // a pointer to the SID, then the SID itself
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut name_size, mut domain_size) = (256, 256);
    let (mut needed, mut kind) = (0, 0);
    // SAFETY: every size is that of its buffer. On success, the first field of
    // `info` points to a valid SID inside `info`.
    unsafe {
        if OpenProcessToken(process.0, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = Handle(token);
        let size = size_of_val(&info) as u32;
        if GetTokenInformation(token.0, TOKEN_USER, info.as_mut_ptr().cast(), size, &mut needed) == 0 {
            return None;
        }
        let ok = LookupAccountSidW(
            null(),
            info[0] as *const c_void,
            name.as_mut_ptr(),
            &mut name_size,
            domain.as_mut_ptr(),
            &mut domain_size,
            &mut kind,
        );
        if ok == 0 {
            return None;
        }
    }
    let text = |buffer: &[u16], size: u32| String::from_utf16_lossy(&buffer[..size as usize]);
    Some(format!("{}\\{}", text(&domain, domain_size), text(&name, name_size)))
}

/// The folder a process is working in. Windows has no official call for this,
/// so it is read from the process's own memory (64-bit layout).
#[cfg(target_pointer_width = "64")]
pub fn current_dir(pid: u32) -> Option<PathBuf> {
    const PARAMETERS_IN_PEB: usize = 0x20;
    const CURRENT_DIRECTORY_IN_PARAMETERS: usize = 0x38;
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ).ok()?;
    let read = |address: usize, buffer: &mut [u16]| -> Option<()> {
        // SAFETY: the size is that of the buffer. A bad address makes the call fail.
        let ok = unsafe {
            ReadProcessMemory(process.0, address, buffer.as_mut_ptr().cast(), size_of_val(buffer), std::ptr::null_mut())
        };
        (ok != 0).then_some(())
    };
    let read_address = |address: usize| -> Option<usize> {
        let mut parts = [0u16; 4];
        read(address, &mut parts)?;
        Some(parts.iter().rev().fold(0, |all, &part| all << 16 | part as usize))
    };

    let mut basic = [0usize; 6]; // PROCESS_BASIC_INFORMATION; the PEB address is second
    // SAFETY: the size is that of the buffer.
    let status = unsafe {
        NtQueryInformationProcess(process.0, 0, basic.as_mut_ptr().cast(), size_of_val(&basic) as u32, std::ptr::null_mut())
    };
    if status != 0 || basic[1] == 0 {
        return None;
    }
    let parameters = read_address(basic[1] + PARAMETERS_IN_PEB)?;
    let mut length = [0u16; 1];
    read(parameters + CURRENT_DIRECTORY_IN_PARAMETERS, &mut length)?;
    let text = read_address(parameters + CURRENT_DIRECTORY_IN_PARAMETERS + 8)?;
    let mut path = vec![0u16; length[0] as usize / 2];
    read(text, &mut path)?;
    Some(OsString::from_wide(&path).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_this_process() {
        let pid = std::process::id();
        let me = Process::new(pid, &names());
        assert_eq!(me.path, std::env::current_exe().ok());
        assert!(me.path.unwrap().ends_with(&me.name));
        assert!(me.user.unwrap().to_lowercase().ends_with(&std::env::var("USERNAME").unwrap().to_lowercase()));
        assert!(me.created.is_some());
        let dir = current_dir(pid).unwrap();
        assert_eq!(dir.components().collect::<PathBuf>(), std::env::current_dir().unwrap());
    }

    #[test]
    fn stops_only_the_process_that_was_looked_up() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let process = Process::new(child.id(), &names());
        let other = Process { created: Some(1), ..process.clone() };
        assert!(!stop_all(&[other], true));
        assert!(child.try_wait().unwrap().is_none());
        assert!(stop_all(&[process], true));
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }
}
