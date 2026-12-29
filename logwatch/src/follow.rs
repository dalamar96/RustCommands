//! Reads the lines that are added to a file.
//!
//! The file is opened anew each time, so it is never in the way of a program
//! that wants to delete, rename or replace it.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CHUNK: usize = 64 * 1024;
/// How long to wait for the rest of an unfinished line before showing it.
const PATIENCE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Utf8,
    /// Written by "command > file" in Windows PowerShell.
    Utf16,
}

pub struct Follower {
    path: PathBuf,
    position: u64,
    encoding: Encoding,
    /// Start of a line whose end has not been written yet.
    partial: Vec<u8>,
    last_data: Instant,
}

impl Follower {
    /// Starts so that `lines` existing lines will be read.
    pub fn open(path: &Path, lines: usize) -> io::Result<Self> {
        let mut follower = Self::waiting(path);
        let mut file = File::open(path)?;
        follower.begin(&mut file)?;
        if lines != usize::MAX {
            let start = follower.position;
            follower.position = last_lines(&mut file, lines, start, follower.encoding)?;
        }
        Ok(follower)
    }

    /// For a file that does not exist yet.
    pub fn waiting(path: &Path) -> Self {
        Follower {
            path: path.into(),
            position: 0,
            encoding: Encoding::Utf8,
            partial: Vec::new(),
            last_data: Instant::now(),
        }
    }

    pub fn name(&self) -> std::path::Display<'_> {
        self.path.display()
    }

    /// Detects the encoding and skips the marker at the start of the file.
    fn begin(&mut self, file: &mut File) -> io::Result<()> {
        let mut marker = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.take(3).read_to_end(&mut marker)?;
        (self.encoding, self.position) = match marker[..] {
            [0xff, 0xfe, ..] => (Encoding::Utf16, 2),
            [0xef, 0xbb, 0xbf] => (Encoding::Utf8, 3),
            _ => (Encoding::Utf8, 0),
        };
        self.partial.clear();
        Ok(())
    }

    /// Passes on all new lines. Returns whether the file was started over.
    /// If `finish`, a last line without a line break is passed on as well.
    pub fn poll(&mut self, finish: bool, mut each: impl FnMut(&str)) -> io::Result<bool> {
        let mut file = File::open(&self.path)?;
        let length = file.metadata()?.len();
        let restarted = length < self.position;
        if restarted || self.position == 0 {
            self.begin(&mut file)?;
        }
        file.seek(SeekFrom::Start(self.position))?;
        let mut chunk = vec![0; CHUNK];
        loop {
            let count = file.read(&mut chunk)?;
            if count == 0 {
                break;
            }
            self.position += count as u64;
            self.last_data = Instant::now();
            self.partial.extend_from_slice(&chunk[..count]);
            let mut start = 0;
            while let Some(end) = find_break(&self.partial[start..], self.encoding) {
                each(&decode(&self.partial[start..start + end], self.encoding));
                start += end;
            }
            self.partial.drain(..start);
        }
        // A crashed program may never finish its last, most telling line.
        if !self.partial.is_empty() && (finish || self.last_data.elapsed() > PATIENCE) {
            let whole = if self.encoding == Encoding::Utf16 { self.partial.len() & !1 } else { self.partial.len() };
            if whole > 0 {
                each(&decode(&self.partial[..whole], self.encoding));
                self.partial.drain(..whole);
            }
        }
        Ok(restarted)
    }
}

/// Length of the first line in `bytes` including its line break.
fn find_break(bytes: &[u8], encoding: Encoding) -> Option<usize> {
    match encoding {
        Encoding::Utf8 => bytes.iter().position(|&b| b == b'\n').map(|i| i + 1),
        Encoding::Utf16 => bytes.chunks(2).position(|c| c == [b'\n', 0]).map(|i| i * 2 + 2),
    }
}

fn decode(bytes: &[u8], encoding: Encoding) -> String {
    let text = match encoding {
        Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Encoding::Utf16 => {
            let units: Vec<u16> = bytes.chunks(2).map(|c| u16::from(c[0]) | u16::from(c[1]) << 8).collect();
            String::from_utf16_lossy(&units)
        }
    };
    text.trim_end_matches(['\r', '\n']).to_string()
}

/// Where the last `lines` lines begin. Reads backwards, so that huge files are
/// no problem.
fn last_lines(file: &mut File, lines: usize, start: u64, encoding: Encoding) -> io::Result<u64> {
    let mut end = file.metadata()?.len().max(start);
    if encoding == Encoding::Utf16 {
        end &= !1;
    }
    if lines == 0 {
        return Ok(end);
    }
    let mut breaks = 0;
    let mut position = end;
    while position > start {
        let size = (position - start).min(CHUNK as u64);
        position -= size;
        file.seek(SeekFrom::Start(position))?;
        let mut chunk = Vec::new();
        file.by_ref().take(size).read_to_end(&mut chunk)?;
        let step = if encoding == Encoding::Utf16 { 2 } else { 1 };
        for index in (0..chunk.len() / step).rev() {
            let unit = &chunk[index * step..(index + 1) * step];
            let after = position + ((index + 1) * step) as u64;
            // The break that ends the last line does not start another one.
            if unit[0] == b'\n' && unit.get(1).is_none_or(|&b| b == 0) && after < end {
                breaks += 1;
                if breaks == lines {
                    return Ok(after);
                }
            }
        }
    }
    Ok(start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    struct TempFile(PathBuf);

    impl TempFile {
        fn new(name: &str, content: &[u8]) -> Self {
            let path = std::env::temp_dir().join(format!("logwatch-{name}-{}", std::process::id()));
            fs::write(&path, content).unwrap();
            TempFile(path)
        }

        fn append(&self, text: &str) {
            fs::OpenOptions::new().append(true).open(&self.0).unwrap().write_all(text.as_bytes()).unwrap();
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn read(follower: &mut Follower, finish: bool) -> Vec<String> {
        let mut lines = Vec::new();
        follower.poll(finish, |line| lines.push(line.to_string())).unwrap();
        lines
    }

    #[test]
    fn follows_additions_and_replacement() {
        let file = TempFile::new("follow", b"one\r\ntwo\r\nthree\r\n");
        let mut follower = Follower::open(&file.0, 2).unwrap();
        assert_eq!(read(&mut follower, false), ["two", "three"]);
        file.append("fo");
        assert!(read(&mut follower, false).is_empty());
        file.append("ur\nfive");
        assert_eq!(read(&mut follower, false), ["four"]);
        assert_eq!(read(&mut follower, true), ["five"]);
        fs::write(&file.0, "new\n").unwrap();
        assert_eq!(read(&mut follower, false), ["new"]);
    }

    #[test]
    fn reads_utf16_and_long_files() {
        let text = "first \u{e9}\r\nsecond \u{4e0a}\r\n"; // the last character contains a 0x0a byte
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let file = TempFile::new("utf16", &bytes);
        assert_eq!(read(&mut Follower::open(&file.0, 99).unwrap(), true), ["first \u{e9}", "second \u{4e0a}"]);
        assert_eq!(read(&mut Follower::open(&file.0, 1).unwrap(), true), ["second \u{4e0a}"]);

        let long: String = (0..30_000).map(|i| format!("line {i}\n")).collect();
        let file = TempFile::new("long", long.as_bytes());
        let lines = read(&mut Follower::open(&file.0, 20_000).unwrap(), true);
        assert_eq!((lines.len(), lines[0].as_str()), (20_000, "line 10000"));
        assert!(read(&mut Follower::open(&file.0, 0).unwrap(), true).is_empty());
    }
}
