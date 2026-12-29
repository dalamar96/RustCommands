//! Colored text, the clock, and yes/no questions.

use std::ffi::c_void;
use std::io::{self, IsTerminal, Write};
use std::os::windows::io::AsRawHandle;

#[link(name = "kernel32")]
extern "system" {
    fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
    fn GetLocalTime(time: *mut [u16; 8]);
}

/// Adds colors, but only where they can be shown.
#[derive(Clone, Copy)]
pub struct Paint(bool);

impl Paint {
    pub fn stdout() -> Self {
        Self::for_stream(&io::stdout())
    }

    pub fn stderr() -> Self {
        Self::for_stream(&io::stderr())
    }

    pub fn off() -> Self {
        Paint(false)
    }

    fn for_stream(stream: &(impl IsTerminal + AsRawHandle)) -> Self {
        const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 4;
        if std::env::var_os("NO_COLOR").is_some() || !stream.is_terminal() {
            return Paint(false);
        }
        let handle = stream.as_raw_handle();
        let mut mode = 0;
        // SAFETY: the handle belongs to an open standard stream.
        Paint(unsafe {
            GetConsoleMode(handle, &mut mode) != 0
                && SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
        })
    }

    fn paint(self, code: &str, text: &str) -> String {
        if self.0 { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() }
    }

    pub fn red(self, text: &str) -> String {
        self.paint("91", text)
    }

    pub fn green(self, text: &str) -> String {
        self.paint("92", text)
    }

    pub fn yellow(self, text: &str) -> String {
        self.paint("93", text)
    }

    pub fn cyan(self, text: &str) -> String {
        self.paint("96", text)
    }

    pub fn dim(self, text: &str) -> String {
        self.paint("90", text)
    }

    pub fn bold(self, text: &str) -> String {
        self.paint("1", text)
    }
}

/// Local time as HH:MM:SS.
pub fn clock() -> String {
    let mut time = [0; 8]; // SYSTEMTIME: hour, minute and second are at 4 to 6
    // SAFETY: SYSTEMTIME is eight u16 values.
    unsafe { GetLocalTime(&mut time) };
    format!("{:02}:{:02}:{:02}", time[4], time[5], time[6])
}

/// Asks a yes/no question. Anything but a typed "y" or "yes" means no.
pub fn confirm(question: &str) -> bool {
    if !io::stdin().is_terminal() {
        eprintln!("{question} [y/N] no (cannot ask here; use -y to agree)");
        return false;
    }
    eprint!("{question} [y/N] ");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}
