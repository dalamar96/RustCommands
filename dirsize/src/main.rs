use dirscan::{human_size, Tree};
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "\
dirsize - show what is taking up space in a folder

Usage: dirsize [PATH] [-n COUNT]

  PATH           Folder to measure (default: current folder)
  -n, --top N    Show only the N largest items (default: 20, 0 = all)
  -h, --help     Show this help
  -V, --version  Show the version";

const BAR_WIDTH: usize = 20;

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Scan { path: PathBuf, top: usize },
}

fn main() -> ExitCode {
    let result = match parse_args(std::env::args_os().skip(1)) {
        Ok(Command::Help) => writeln!(io::stdout(), "{HELP}"),
        Ok(Command::Version) => {
            writeln!(io::stdout(), "dirsize {}", env!("CARGO_PKG_VERSION"))
        }
        Ok(Command::Scan { path, top }) => match dirscan::scan(&path) {
            Ok(tree) => {
                let written = print_report(&path, &tree, top);
                // The process is about to end; freeing millions of names only costs time.
                std::mem::forget(tree);
                written
            }
            Err(e) => {
                eprintln!("dirsize: cannot read '{}': {e}", path.display());
                return ExitCode::from(1);
            }
        },
        Err(message) => {
            eprintln!("dirsize: {message}\nTry 'dirsize --help'.");
            return ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        // The reader of a pipe closed early; that is not a failure.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dirsize: cannot write output: {e}");
            ExitCode::from(1)
        }
    }
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Command, String> {
    let mut path = None;
    let mut top = 20;
    let mut args = args.into_iter();

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help" | "/?") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            Some("-n" | "--top") => {
                let value = args.next().ok_or("-n needs a number")?;
                top = value
                    .to_str()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| format!("'{}' is not a valid count", value.display()))?;
            }
            Some(flag) if flag.starts_with('-') => {
                return Err(format!("unknown option '{flag}'"));
            }
            _ if path.is_some() => return Err("only one PATH is allowed".into()),
            _ => path = Some(PathBuf::from(arg)),
        }
    }

    Ok(Command::Scan {
        path: path.unwrap_or_else(|| PathBuf::from(".")),
        top,
    })
}

fn print_report(root: &Path, tree: &Tree, top: usize) -> io::Result<()> {
    let total = tree.nodes[0].size;
    let items = tree.children(0);
    let shown = if top == 0 { items.len() } else { top.min(items.len()) };
    let mut out = BufWriter::new(io::stdout().lock());

    for &id in &items[..shown] {
        let item = &tree.nodes[id as usize];
        let share = if total == 0 {
            0.0
        } else {
            item.size as f64 / total as f64
        };
        let bar = "#".repeat((share * BAR_WIDTH as f64).round() as usize);
        let slash = if item.is_dir { "\\" } else { "" };
        writeln!(
            out,
            "{:>10}  {:>5.1}%  [{bar:<BAR_WIDTH$}]  {}{slash}",
            human_size(item.size),
            share * 100.0,
            item.name,
        )?;
    }
    if shown < items.len() {
        writeln!(out, "... and {} more (use -n 0 to show all)", items.len() - shown)?;
    }
    writeln!(out, "\n{:>10}  total in {}", human_size(total), root.display())?;
    out.flush()?;

    if tree.skipped > 0 {
        eprintln!("Note: {} item(s) could not be read and were not counted.", tree.skipped);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_arguments() {
        let scan = |path: &str, top| Ok(Command::Scan { path: path.into(), top });
        assert_eq!(parse(&[]), scan(".", 20));
        assert_eq!(parse(&["C:\\x", "-n", "5"]), scan("C:\\x", 5));
        assert_eq!(parse(&["/?"]), Ok(Command::Help));
        assert!(parse(&["-n"]).is_err());
        assert!(parse(&["-n", "abc"]).is_err());
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
    }
}
