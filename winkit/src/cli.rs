//! What every tool's `main` has in common.
//!
//! Exit codes: 0 = fine, 1 = the tool found a problem (or found nothing),
//! 2 = the tool itself could not do its job.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

pub enum Error {
    /// Not an error: the user asked for the help text.
    Help,
    /// Wrong arguments.
    Usage(String),
    Failed(String),
    /// Output could not be written.
    Output(io::Error),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Output(e)
    }
}

pub struct Args(VecDeque<OsString>);

/// Yields each argument as text for matching flags, and unchanged for paths.
impl Iterator for Args {
    type Item = (String, OsString);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.pop_front().map(|a| (a.to_string_lossy().into_owned(), a))
    }
}

impl Args {
    pub fn new(args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        Args(args.into_iter().map(Into::into).collect())
    }

    /// The text that must follow `flag`.
    pub fn text(&mut self, flag: &str) -> Result<String, Error> {
        self.next().map(|a| a.0).ok_or_else(|| Error::Usage(format!("{flag} needs a value")))
    }

    /// The number that must follow `flag`.
    pub fn number<T: std::str::FromStr>(&mut self, flag: &str) -> Result<T, Error> {
        let text = self.text(flag)?;
        text.parse().map_err(|_| Error::Usage(format!("'{text}' is not a valid number for {flag}")))
    }

    pub fn rest(self) -> Vec<OsString> {
        self.0.into()
    }
}

/// The result for a flag that the tool does not know itself.
pub fn other_flag(flag: &str) -> Error {
    match flag {
        "-h" | "--help" | "/?" => Error::Help,
        _ => Error::Usage(format!("unknown option '{flag}'")),
    }
}

/// cmd turns "C:\My Folder\" into C:\My Folder" (stray quote); undo that.
pub fn to_path(arg: OsString) -> PathBuf {
    match arg.to_str() {
        Some(text) => text.trim_end_matches('"').into(),
        None => arg.into(),
    }
}

/// Runs a tool. `body` returns the exit code.
pub fn run(name: &str, version: &str, help: &str, body: impl FnOnce(Args) -> Result<u8, Error>) -> ExitCode {
    let args = Args::new(std::env::args_os().skip(1));
    let result = match args.0.front().and_then(|a| a.to_str()) {
        Some("-V" | "--version") => print(&format!("{name} {version}")),
        Some("-h" | "--help" | "/?") => Err(Error::Help),
        _ => body(args),
    };
    let result = match result {
        Err(Error::Help) => print(help),
        other => other,
    };
    match result {
        Ok(code) => ExitCode::from(code),
        // The reader of a pipe closed early; that is not a failure.
        Err(Error::Output(e)) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(Error::Output(e)) => fail(name, &e.to_string()),
        Err(Error::Failed(message)) => fail(name, &message),
        Err(Error::Usage(message)) => fail(name, &format!("{message}\nTry '{name} --help'.")),
        Err(Error::Help) => unreachable!("handled above"),
    }
}

fn print(text: &str) -> Result<u8, Error> {
    use io::Write;
    writeln!(io::stdout(), "{text}")?;
    Ok(0)
}

fn fail(name: &str, message: &str) -> ExitCode {
    eprintln!("{name}: {message}");
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values() {
        let mut args = Args::new(["5", "x"]);
        assert!(matches!(args.number::<u32>("-n"), Ok(5)));
        assert!(matches!(args.number::<u32>("-n"), Err(Error::Usage(_))));
        assert!(matches!(args.text("-n"), Err(Error::Usage(_))));
        assert_eq!(to_path("C:\\My Folder\"".into()), PathBuf::from("C:\\My Folder"));
    }
}
