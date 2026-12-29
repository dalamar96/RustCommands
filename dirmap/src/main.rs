mod console;
mod map;

use dirscan::human_size;
use std::ffi::OsString;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
dirmap - draw a treemap of disk usage in the terminal

Usage: dirmap [PATH] [options]

  PATH            Folder to map (default: current folder)
  -d, --depth N   Levels of folders to label (default: 2)
  -W, --width N   Map width in columns (default: fit the window)
  -H, --height N  Map height in rows (default: fit the window)
      --color     Use colors even when piped
      --plain     Use letters instead of colors (automatic when piped)
  -h, --help      Show this help
  -V, --version   Show the version

Bigger area = more space used. Color = type of file.";

const MAX_SIDE: usize = 1000;

#[derive(Debug, PartialEq)]
struct Options {
    path: PathBuf,
    depth: usize,
    width: Option<usize>,
    height: Option<usize>,
    /// None picks colors only if the output is a console that supports them.
    color: Option<bool>,
}

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Map(Options),
}

fn main() -> ExitCode {
    let result = match parse_args(std::env::args_os().skip(1)) {
        Ok(Command::Help) => writeln!(io::stdout(), "{HELP}"),
        Ok(Command::Version) => writeln!(io::stdout(), "dirmap {}", env!("CARGO_PKG_VERSION")),
        Ok(Command::Map(options)) => match run(&options) {
            Ok(written) => written,
            Err(e) => {
                eprintln!("dirmap: cannot read '{}': {e}", options.path.display());
                return ExitCode::from(1);
            }
        },
        Err(message) => {
            eprintln!("dirmap: {message}\nTry 'dirmap --help'.");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // The reader of a pipe closed early; that is not a failure.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dirmap: cannot write output: {e}");
            ExitCode::from(1)
        }
    }
}

/// The outer error is a failed scan, the inner one a failed write.
fn run(options: &Options) -> io::Result<io::Result<()>> {
    let size = console::size();
    let console_colors = io::stdout().is_terminal() && console::enable_colors();
    let color = options
        .color
        .unwrap_or(console_colors && std::env::var_os("NO_COLOR").is_none());
    // One column is left free so that full rows never wrap, and some rows for
    // the total, the legend and the prompt.
    let (columns, rows) = size.map_or((100, 30), |(w, h)| (w.saturating_sub(1), h.saturating_sub(6)));
    let width = options.width.unwrap_or(columns).clamp(20, MAX_SIDE);
    let height = options.height.unwrap_or(rows).clamp(6, MAX_SIDE);

    let show_status = io::stderr().is_terminal();
    if show_status {
        eprint!("Scanning...");
    }
    let scanned = dirscan::scan(&options.path);
    if show_status {
        eprint!("\r           \r");
    }
    let tree = scanned?;

    let map = map::Map::new(&tree, width, height, options.depth);
    let mut out = BufWriter::new(io::stdout().lock());
    let written = map
        .write(&mut out, color)
        .and_then(|()| {
            let total = human_size(tree.nodes[0].size);
            writeln!(out, "\n{total} in {}", options.path.display())
        })
        .and_then(|()| map::write_legend(&mut out, &tree, width, color))
        .and_then(|()| out.flush());
    if written.is_ok() && tree.skipped > 0 {
        eprintln!("Note: {} item(s) could not be read and were not counted.", tree.skipped);
    }
    // The process is about to end; freeing millions of names only costs time.
    std::mem::forget(tree);
    Ok(written)
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut path = None;
    let (mut depth, mut width, mut height, mut color) = (2, None, None, None);
    let mut args = args.into_iter();

    while let Some(arg) = args.next() {
        let mut number = |flag: &str| -> Result<usize, String> {
            let value = args.next().ok_or_else(|| format!("{flag} needs a number"))?;
            value
                .to_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("'{}' is not a valid number", value.to_string_lossy()))
        };
        match arg.to_str() {
            Some("-h" | "--help" | "/?") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            Some(f @ ("-d" | "--depth")) => depth = number(f)?,
            Some(f @ ("-W" | "--width")) => width = Some(number(f)?),
            Some(f @ ("-H" | "--height")) => height = Some(number(f)?),
            Some("--color") => color = Some(true),
            Some("--plain") => color = Some(false),
            Some(flag) if flag.starts_with('-') => return Err(format!("unknown option '{flag}'")),
            _ if path.is_some() => return Err("only one PATH is allowed".into()),
            // cmd turns "C:\My Folder\" into C:\My Folder" (stray quote).
            Some(text) => path = Some(PathBuf::from(text.trim_end_matches('"'))),
            None => path = Some(PathBuf::from(arg)),
        }
    }
    Ok(Command::Map(Options {
        path: path.unwrap_or_else(|| PathBuf::from(".")),
        depth,
        width,
        height,
        color,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_arguments() {
        let Ok(Command::Map(o)) = parse(&["C:\\My Folder\"", "-d", "3", "-W", "80"]) else {
            panic!("expected a map");
        };
        assert_eq!(o.path, PathBuf::from("C:\\My Folder"));
        assert_eq!((o.depth, o.width, o.height, o.color), (3, Some(80), None, None));
        assert_eq!(parse(&["/?"]), Ok(Command::Help));
        assert!(parse(&["-d"]).is_err());
        assert!(parse(&["-W", "x"]).is_err());
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
    }
}
