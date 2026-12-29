//! The few Windows console calls the standard library does not offer.

use std::ffi::c_void;

const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

#[repr(C)]
#[derive(Default)]
struct ScreenBufferInfo {
    size: [i16; 2],
    cursor: [i16; 2],
    attributes: u16,
    window: [i16; 4], // left, top, right, bottom
    maximum_window_size: [i16; 2],
}

#[link(name = "kernel32")]
extern "system" {
    fn GetStdHandle(kind: u32) -> *mut c_void;
    fn GetConsoleScreenBufferInfo(handle: *mut c_void, info: *mut ScreenBufferInfo) -> i32;
    fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
}

/// Columns and rows of the visible window, or None if output is redirected.
pub fn size() -> Option<(usize, usize)> {
    let mut info = ScreenBufferInfo::default();
    // SAFETY: `info` matches CONSOLE_SCREEN_BUFFER_INFO and outlives the call;
    // an invalid handle makes the call fail and return 0.
    let ok = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) };
    let [left, top, right, bottom] = info.window.map(i32::from);
    (ok != 0).then(|| ((right - left + 1).max(1) as usize, (bottom - top + 1).max(1) as usize))
}

/// Makes the console understand color codes. False if it cannot.
pub fn enable_colors() -> bool {
    let mut mode = 0;
    // SAFETY: `mode` outlives the calls; an invalid handle makes them return 0.
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        GetConsoleMode(handle, &mut mode) != 0
            && SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}
