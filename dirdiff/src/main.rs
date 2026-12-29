mod compare;

use compare::{Comparison, Difference};
use dirscan::human_size;
use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use winkit::cli::{self, Args, Error};
use winkit::console::Paint;

const HELP: &str = "\
dirdiff - compare two folders

Usage: dirdiff OLD NEW [options]

  -x, --skip NAME  Leave out files and folders with this name, such as target
                   or .git (can be repeated)
  -a, --all        List every file in folders that are only on one side
      --full       Read all files, even if size and time are the same
  -h, --help       Show this help
  -V, --version    Show the version

  + only in NEW    - only in OLD    ~ different

Files with the same size and time count as equal unless --full is used. If
only the times differ, the contents are compared.

Exit code: 0 = no differences, 1 = differences, 2 = error, or something could
not be read.";

fn main() -> ExitCode {
    cli::run("dirdiff", env!("CARGO_PKG_VERSION"), HELP, run)
}

#[derive(Default)]
pub struct Options {
    skip: HashSet<String>,
    all: bool,
    full: bool,
}

fn run(mut args: Args) -> Result<u8, Error> {
    let mut options = Options::default();
    let mut folders: Vec<PathBuf> = Vec::new();
    while let Some((text, arg)) = args.next() {
        match text.as_str() {
            "-x" | "--skip" => {
                options.skip.insert(args.text("-x")?.trim_end_matches(['\\', '/']).to_lowercase());
            }
            "-a" | "--all" => options.all = true,
            "--full" => options.full = true,
            flag if flag.starts_with('-') || flag == "/?" => return Err(cli::other_flag(flag)),
            _ => folders.push(cli::to_path(arg)),
        }
    }
    let [old, new] = &folders[..] else {
        return Err(Error::Usage("two folders are needed".into()));
    };
    for folder in [old, new] {
        std::fs::read_dir(folder)
            .map_err(|e| Error::Failed(format!("cannot read folder '{}': {e}", folder.display())))?;
    }

    let paint = Paint::stdout();
    let mut out = BufWriter::new(io::stdout().lock());
    let Comparison { mut differences, same, unreadable } = compare::compare(old, new, &options);
    differences.sort_by_cached_key(|d| d.path().to_lowercase());
    let (mut added, mut removed, mut changed) = (0, 0, 0);
    for difference in &differences {
        match difference {
            Difference::OneSided { path, in_new, files, size, is_dir } => {
                *(if *in_new { &mut added } else { &mut removed }) += files;
                let detail = if *is_dir {
                    format!("\\  ({files} file(s), {})", human_size(*size))
                } else {
                    format!("  ({})", human_size(*size))
                };
                let line = format!("{} {path}", if *in_new { '+' } else { '-' });
                let line = if *in_new { paint.green(&line) } else { paint.red(&line) };
                writeln!(out, "{line}{}", paint.dim(&detail))?;
            }
            Difference::Changed { path, detail } => {
                changed += 1;
                writeln!(out, "{}  {}", paint.yellow(&format!("~ {path}")), paint.dim(&format!("({detail})")))?;
            }
        }
    }
    if !differences.is_empty() {
        writeln!(out)?;
    }
    writeln!(out, "{added} file(s) added, {removed} removed, {changed} changed, {same} the same")?;
    out.flush()?;
    for path in &unreadable {
        eprintln!("Could not read {path}");
    }
    Ok(if !unreadable.is_empty() { 2 } else { !differences.is_empty() as u8 })
}
