mod check;
mod pe;

use check::Problem;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use winkit::cli::{self, Args, Error};
use winkit::console::Paint;

const HELP: &str = "\
dllcheck - find the DLLs a program needs but cannot load

Usage: dllcheck FILE [options]

  FILE           Program or DLL to check
  -a, --all      List every DLL and where it was found
  -h, --help     Show this help
  -V, --version  Show the version

Checks for missing DLLs, 32-bit/64-bit mix-ups, and DLLs that lack a needed
function. DLLs that a program looks for only once it runs (plugins, and most
of .NET) are not listed in the file, so they cannot be checked.

Exit code: 0 = no problem found, 1 = something is wrong, 2 = error.";

fn main() -> ExitCode {
    cli::run("dllcheck", env!("CARGO_PKG_VERSION"), HELP, run)
}

fn run(args: Args) -> Result<u8, Error> {
    let (mut file, mut all) = (None, false);
    for (text, arg) in args {
        match text.as_str() {
            "-a" | "--all" => all = true,
            flag if flag.starts_with('-') || flag == "/?" => return Err(cli::other_flag(flag)),
            _ if file.is_some() => return Err(Error::Usage("only one FILE is allowed".into())),
            _ => file = Some(cli::to_path(arg)),
        }
    }
    let file = file.ok_or_else(|| Error::Usage("FILE is missing".into()))?;
    let path = locate(&file).ok_or_else(|| Error::Failed(format!("cannot find '{}'", file.display())))?;
    let fail = |e: String| Error::Failed(format!("cannot check '{}': {e}", path.display()));
    let path = std::path::absolute(&path).map_err(|e| fail(e.to_string()))?;
    let report = check::check(&path).map_err(fail)?;

    let paint = Paint::stdout();
    let mut out = io::stdout().lock();
    writeln!(out, "{} ({})", path.display(), pe::machine_name(report.machine))?;
    if all {
        for (name, location) in &report.found {
            let place = location.as_ref().map_or("part of Windows".into(), |p| p.display().to_string());
            writeln!(out, "  {name:<36}  {}", paint.dim(&place))?;
        }
    }
    let mut serious = 0;
    for problem in &report.problems {
        let (label, text, optional) = match problem {
            Problem::Missing { dll, needed_by, optional } => ("MISSING", format!("{dll}  (needed by {needed_by})"), *optional),
            Problem::WrongMachine { dll, needed_by, path, machine, optional } => (
                "WRONG KIND",
                format!("{dll}  (needed by {needed_by}): {} is {}", path.display(), pe::machine_name(*machine)),
                *optional,
            ),
            Problem::MissingFunctions { dll, needed_by, functions, optional } => {
                let more = functions.len().saturating_sub(3);
                let mut list = functions.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                if more > 0 {
                    list += &format!(" and {more} more");
                }
                ("WRONG VERSION", format!("{dll}  (needed by {needed_by}) lacks {list}"), *optional)
            }
        };
        if optional {
            writeln!(out, "  {}  {text}, but only for some features", paint.yellow(label))?;
        } else {
            serious += 1;
            writeln!(out, "  {}  {text}", paint.red(label))?;
        }
        if let Problem::Missing { dll, .. } = problem {
            if let Some(hint) = check::hint(dll) {
                writeln!(out, "    {hint}")?;
            }
        }
    }
    if report.dotnet {
        writeln!(out, "  This is a .NET program; most of what it needs cannot be checked here.")?;
    }
    if serious == 0 {
        writeln!(out, "  {}", paint.green(&format!("No problem found; {} DLL(s) checked.", report.found.len())))?;
    }
    Ok((serious > 0) as u8)
}

/// Accepts program names the way a terminal does: without .exe, or from PATH.
fn locate(file: &Path) -> Option<PathBuf> {
    let with_exe = PathBuf::from(format!("{}.exe", file.display()));
    let folders = std::env::var_os("PATH").filter(|_| file.components().count() == 1);
    let folders = folders.iter().flat_map(std::env::split_paths);
    std::iter::once(PathBuf::new())
        .chain(folders)
        .flat_map(|folder| [folder.join(file), folder.join(&with_exe)])
        .find(|path| path.is_file())
}
