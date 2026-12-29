//! Lists folders through the Windows API, because the standard library does not
//! offer the file IDs needed to recognize hard links.

use std::ffi::{c_void, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null_mut;

const ATTRIBUTE_DIRECTORY: u32 = 0x10;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const ATTRIBUTE_SPARSE_OR_COMPRESSED: u32 = 0x200 | 0x800;

#[link(name = "kernel32")]
extern "system" {
    fn GetCompressedFileSizeW(name: *const u16, high: *mut u32) -> u32;
    fn GetFileInformationByHandleEx(file: *mut c_void, class: i32, info: *mut c_void, size: u32) -> i32;
    fn GetVolumeInformationByHandleW(
        file: *mut c_void,
        name: *mut u16,
        name_size: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        system_name: *mut u16,
        system_name_size: u32,
    ) -> i32;
}

pub struct Entry {
    pub name: OsString,
    /// False for links to folders, which must not be followed.
    pub is_dir: bool,
    pub size: u64,
    pub file_id: Option<u64>,
}

pub struct Listing {
    pub entries: Vec<Entry>,
    pub unreadable: u64,
}

/// Reusable space for `read`; u64 because Windows wants 8-byte alignment.
pub fn buffer() -> Vec<u64> {
    vec![0; 8 * 1024]
}

fn open_folder(path: &Path) -> io::Result<File> {
    const FILE_LIST_DIRECTORY: u32 = 1;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // required for folders
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

/// Whether the drive that holds `folder` can have hard links. On others, such
/// as USB sticks with FAT, file IDs are not reliable either.
pub fn supports_hard_links(folder: &Path) -> io::Result<bool> {
    const FILE_SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;
    fs::read_dir(folder)?; // fails if it is not a readable folder
    let Ok(file) = open_folder(folder) else { return Ok(false) };
    let mut flags = 0;
    // SAFETY: the handle is open, and unwanted results may be null.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    Ok(ok != 0 && flags & FILE_SUPPORTS_HARD_LINKS != 0)
}

pub fn read(folder: &Path, buffer: &mut [u64]) -> io::Result<Listing> {
    const FILE_ID_BOTH_DIRECTORY_INFO: i32 = 10;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const ERROR_NO_MORE_FILES: i32 = 18;

    let file = open_folder(folder)?;
    let mut entries = Vec::new();
    let mut first = true;
    loop {
        // SAFETY: the handle is open, and the size is that of the buffer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_ID_BOTH_DIRECTORY_INFO,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer) as u32,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND) => Ok(Listing { entries, unreadable: 0 }),
                // Some network drives do not support this kind of listing.
                _ if first => read_without_ids(folder),
                _ => Ok(Listing { entries, unreadable: 1 }),
            };
        }
        first = false;
        // SAFETY: any initialized u64 slice can be viewed as bytes.
        let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), size_of_val(buffer)) };
        parse(folder, bytes, &mut entries);
    }
}

/// Reads a chain of FILE_ID_BOTH_DIR_INFO records.
fn parse(folder: &Path, mut record: &[u8], entries: &mut Vec<Entry>) {
    const NAME_OFFSET: usize = 104;
    const NAME_SURROGATE: u32 = 0x2000_0000; // tag of symbolic links and junctions
    loop {
        let u32_at = |i: usize| u32::from_ne_bytes(record[i..i + 4].try_into().unwrap());
        let u64_at = |i: usize| u64::from_ne_bytes(record[i..i + 8].try_into().unwrap());
        let next = u32_at(0) as usize;
        let length = u64_at(40);
        let attributes = u32_at(56);
        let name_length = u32_at(60) as usize;
        let reparse_tag = u32_at(64);
        let file_id = u64_at(96);
        let name: Vec<u16> = record[NAME_OFFSET..NAME_OFFSET + name_length]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_ne_bytes(c))
            .collect();
        let name = OsString::from_wide(&name);

        if name != "." && name != ".." {
            let is_link = attributes & ATTRIBUTE_REPARSE_POINT != 0 && reparse_tag & NAME_SURROGATE != 0;
            let is_folder = attributes & ATTRIBUTE_DIRECTORY != 0;
            entries.push(Entry {
                is_dir: is_folder && !is_link,
                size: if is_folder { 0 } else { disk_size(&folder.join(&name), length, attributes) },
                // 0 and all ones mean that the drive has no ID for the file.
                file_id: (file_id != 0 && file_id != u64::MAX).then_some(file_id),
                name,
            });
        }
        if next == 0 {
            return;
        }
        record = &record[next..];
    }
}

fn read_without_ids(folder: &Path) -> io::Result<Listing> {
    let mut listing = Listing { entries: Vec::new(), unreadable: 0 };
    for entry in fs::read_dir(folder)? {
        match entry.and_then(|e| Ok((e.metadata()?, e))) {
            Ok((meta, e)) => listing.entries.push(Entry {
                name: e.file_name(),
                is_dir: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { disk_size(&e.path(), meta.len(), meta.file_attributes()) },
                file_id: None,
            }),
            Err(_) => listing.unreadable += 1,
        }
    }
    Ok(listing)
}

/// Space a file takes up. Sparse files (such as virtual disks and online-only
/// cloud files) and compressed files can use far less than their length. Only
/// those need the extra system call, so the scan stays fast.
fn disk_size(path: &Path, length: u64, attributes: u32) -> u64 {
    if attributes & ATTRIBUTE_SPARSE_OR_COMPRESSED == 0 {
        return length;
    }
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut high = 0;
    // SAFETY: `name` is null-terminated, and both pointers outlive the call.
    let low = unsafe { GetCompressedFileSizeW(name.as_ptr(), &mut high) };
    // u32::MAX signals an error, except for the rare file with that low half.
    if low == u32::MAX {
        return length;
    }
    u64::from(high) << 32 | u64::from(low)
}
