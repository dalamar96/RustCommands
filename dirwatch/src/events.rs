//! Receives raw change events from Windows.

use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::mpsc::Sender;

#[link(name = "kernel32")]
extern "system" {
    fn ReadDirectoryChangesW(
        folder: *mut c_void,
        buffer: *mut c_void,
        size: u32,
        subfolders: i32,
        filter: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
        completion: *const c_void,
    ) -> i32;
}

pub enum Action {
    Created,
    Modified,
    Deleted,
    Renamed { from: String },
}

pub enum Event {
    /// What happened, and to which path below the watched folder.
    Changes(Vec<(Action, String)>),
    /// Changes came faster than they could be read.
    Lost,
    Failed(io::Error),
}

pub fn open(folder: &Path) -> io::Result<File> {
    const FILE_LIST_DIRECTORY: u32 = 1;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // required for folders
    fs::read_dir(folder)?; // fails if it is not a readable folder
    OpenOptions::new().access_mode(FILE_LIST_DIRECTORY).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(folder)
}

/// Sends events until the folder disappears or nobody listens anymore.
pub fn read_all(folder: &File, sender: &Sender<Event>) {
    const NAMES_SIZES_AND_WRITES: u32 = 0x01 | 0x02 | 0x08 | 0x10;
    let mut buffer = vec![0u32; 16 * 1024]; // 64 KB, the most that network drives allow
    let mut old_name = None;
    loop {
        let mut returned = 0;
        // SAFETY: the handle is open, and the size is that of the buffer.
        let ok = unsafe {
            ReadDirectoryChangesW(
                folder.as_raw_handle(),
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer[..]) as u32,
                1,
                NAMES_SIZES_AND_WRITES,
                &mut returned,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        let event = if ok == 0 {
            Event::Failed(io::Error::last_os_error())
        } else if returned == 0 {
            Event::Lost
        } else {
            // SAFETY: any initialized u32 slice can be viewed as bytes.
            let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), returned as usize) };
            Event::Changes(parse(bytes, &mut old_name))
        };
        if sender.send(event).is_err() || ok == 0 {
            return;
        }
    }
}

/// Reads a chain of FILE_NOTIFY_INFORMATION records. The two halves of a
/// rename can arrive separately, so the old name is kept in between.
fn parse(mut record: &[u8], old_name: &mut Option<String>) -> Vec<(Action, String)> {
    let mut changes = Vec::new();
    loop {
        let u32_at = |i: usize| u32::from_ne_bytes(record[i..i + 4].try_into().unwrap());
        let (next, action, length) = (u32_at(0) as usize, u32_at(4), u32_at(8) as usize);
        let units: Vec<u16> =
            record[12..12 + length].as_chunks::<2>().0.iter().map(|&c| u16::from_ne_bytes(c)).collect();
        let path = String::from_utf16_lossy(&units);
        match action {
            1 => changes.push((Action::Created, path)),
            2 => changes.push((Action::Deleted, path)),
            3 => changes.push((Action::Modified, path)),
            4 => *old_name = Some(path),
            5 => changes.push(match old_name.take() {
                Some(from) => (Action::Renamed { from }, path),
                None => (Action::Created, path),
            }),
            _ => {}
        }
        if next == 0 {
            return changes;
        }
        record = &record[next..];
    }
}
