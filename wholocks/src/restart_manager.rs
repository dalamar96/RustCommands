//! Asks the Windows Restart Manager, which installers use to find out what
//! must be closed before replacing files. Loaded at run time because the GNU
//! toolchain has no link library for it.

use std::collections::BTreeSet;
use std::ffi::{c_char, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null;
use std::sync::OnceLock;

/// RM_PROCESS_INFO: the PID, 164 more u32 values of start time, names and
/// state, which are not needed here.
const INFO_LENGTH: usize = 167;

type StartSession = unsafe extern "system" fn(*mut u32, u32, *mut u16) -> u32;
type RegisterResources =
    unsafe extern "system" fn(u32, u32, *const *const u16, u32, *const c_void, u32, *const *const u16) -> u32;
type GetList = unsafe extern "system" fn(u32, *mut u32, *mut u32, *mut u32, *mut u32) -> u32;
type EndSession = unsafe extern "system" fn(u32) -> u32;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, reserved: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
}

struct Api {
    start: StartSession,
    register: RegisterResources,
    list: GetList,
    end: EndSession,
}

fn api() -> io::Result<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    let load = || {
        const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
        let name: Vec<u16> = "rstrtmgr.dll\0".encode_utf16().collect();
        // SAFETY: the names are null-terminated, and the function types are
        // those that Windows documents.
        unsafe {
            let module = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return None;
            }
            let find = |name: &std::ffi::CStr| {
                let address = GetProcAddress(module, name.as_ptr());
                (!address.is_null()).then_some(address)
            };
            Some(Api {
                start: std::mem::transmute::<*mut c_void, StartSession>(find(c"RmStartSession")?),
                register: std::mem::transmute::<*mut c_void, RegisterResources>(find(c"RmRegisterResources")?),
                list: std::mem::transmute::<*mut c_void, GetList>(find(c"RmGetList")?),
                end: std::mem::transmute::<*mut c_void, EndSession>(find(c"RmEndSession")?),
            })
        }
    };
    API.get_or_init(load).as_ref().ok_or_else(|| io::Error::other("the Restart Manager is not available"))
}

fn check(error: u32) -> io::Result<()> {
    if error == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(error as i32)) }
}

/// PIDs of all programs that have at least one of `files` open.
pub fn users_of(files: &[PathBuf]) -> io::Result<BTreeSet<u32>> {
    let api = api()?;
    let mut session = 0;
    let mut key = [0u16; 33];
    // SAFETY: the key buffer has the required 33 characters.
    check(unsafe { (api.start)(&mut session, 0, key.as_mut_ptr()) })?;
    let result = query(api, session, files);
    // SAFETY: the session was started above.
    unsafe { (api.end)(session) };
    result
}

fn query(api: &Api, session: u32, files: &[PathBuf]) -> io::Result<BTreeSet<u32>> {
    const ERROR_MORE_DATA: u32 = 234;
    for batch in files.chunks(1000) {
        let names: Vec<Vec<u16>> = batch.iter().map(|f| f.as_os_str().encode_wide().chain([0]).collect()).collect();
        let pointers: Vec<*const u16> = names.iter().map(|n| n.as_ptr()).collect();
        // SAFETY: there are as many pointers to null-terminated names as stated.
        check(unsafe { (api.register)(session, pointers.len() as u32, pointers.as_ptr(), 0, null(), 0, null()) })?;
    }
    let mut capacity = 16u32;
    loop {
        let mut infos = vec![[0u32; INFO_LENGTH]; capacity as usize];
        let (mut needed, mut count, mut reasons) = (0, capacity, 0);
        // SAFETY: `count` is the number of entries that fit in `infos`.
        let error = unsafe { (api.list)(session, &mut needed, &mut count, infos.as_mut_ptr().cast(), &mut reasons) };
        if error == ERROR_MORE_DATA && capacity < 100_000 {
            capacity = needed.max(capacity) * 2;
            continue;
        }
        check(error)?;
        return Ok(infos[..count as usize].iter().map(|info| info[0]).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_a_file_only_while_it_is_open() {
        let path = std::env::temp_dir().join(format!("wholocks-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let files = [path.clone()];
        let open = users_of(&files).unwrap();
        drop(file);
        let closed = users_of(&files).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(open.contains(&std::process::id()));
        assert!(!closed.contains(&std::process::id()));
    }
}
