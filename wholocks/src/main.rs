mod restart_manager;

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use winkit::cli::{self, Args, Error};
use winkit::console::Paint;
use winkit::process::{self, Process};

const HELP: &str = "\
wholocks - show which programs have a file or folder open

Usage: wholocks PATH... [options]

  PATH           File, or folder to check with everything in it
  -k, --kill     Offer to stop the programs that are found
  -y, --yes      With --kill: stop them without asking
  -h, --help     Show this help
  -V, --version  Show the version

For folders, programs that merely work inside them (such as a terminal) are
shown too, because they also prevent deleting or renaming.

Exit code: 0 = something is using it, 1 = nothing found, 2 = error.";

/// Finding which files are open takes several queries per file.
const MAX_FILES_SHOWN: usize = 10;

fn main() -> ExitCode {
    cli::run("wholocks", env!("CARGO_PKG_VERSION"), HELP, run)
}

fn run(args: Args) -> Result<u8, Error> {
    let (mut targets, mut kill, mut yes) = (Vec::new(), false, false);
    for (text, arg) in args {
        match text.as_str() {
            "-k" | "--kill" => kill = true,
            "-y" | "--yes" => yes = true,
            flag if flag.starts_with('-') || flag == "/?" => return Err(cli::other_flag(flag)),
            _ => targets.push(cli::to_path(arg)),
        }
    }
    if targets.is_empty() {
        return Err(Error::Usage("PATH is missing".into()));
    }

    let paint = Paint::stdout();
    let names = process::names();
    let mut found: Vec<Process> = Vec::new();
    for target in &targets {
        let fail = |e: io::Error| Error::Failed(format!("cannot check '{}': {e}", target.display()));
        let path = std::path::absolute(target).map_err(fail)?;
        let is_dir = fs::metadata(&path).map_err(fail)?.is_dir();
        let (files, unreadable) = if is_dir { files_below(&path) } else { (vec![path.clone()], 0) };

        let mut open_files: Vec<(PathBuf, BTreeSet<u32>)> = Vec::new();
        let holders = restart_manager::users_of(&files).map_err(fail)?;
        if is_dir && !holders.is_empty() {
            find_open(&files, &mut open_files).map_err(fail)?;
        }
        let workers: BTreeSet<u32> = if is_dir {
            names.keys().copied().filter(|&pid| works_in(pid, &path)).collect()
        } else {
            BTreeSet::new()
        };

        let mut out = io::stdout().lock();
        if holders.is_empty() && workers.is_empty() {
            writeln!(out, "{}: {}", target.display(), paint.green("no program found using it"))?;
        } else {
            writeln!(out, "{}:", target.display())?;
        }
        for pid in holders.union(&workers) {
            let process = Process::new(*pid, &names);
            writeln!(out, "  {}", process.summary(paint))?;
            if let Some(path) = &process.path {
                writeln!(out, "    {}", path.display())?;
            }
            for (file, _) in open_files.iter().filter(|(_, pids)| pids.contains(pid)) {
                writeln!(out, "    has open: {}", paint.yellow(&shorten(file, &path)))?;
            }
            if workers.contains(pid) {
                writeln!(out, "    {}", paint.yellow("is working in this folder"))?;
            }
            if !found.iter().any(|p| p.pid == *pid) {
                found.push(process);
            }
        }
        if open_files.len() >= MAX_FILES_SHOWN {
            writeln!(out, "  (more files may be open; only {MAX_FILES_SHOWN} are looked up)")?;
        }
        if unreadable > 0 {
            eprintln!("Note: {unreadable} folder(s) inside could not be read.");
        }
    }

    if kill && !process::stop_all(&found, yes) {
        return Err(Error::Failed("not every program was stopped".into()));
    }
    Ok(found.is_empty() as u8)
}

fn shorten(file: &Path, root: &Path) -> String {
    file.strip_prefix(root).unwrap_or(file).display().to_string()
}

fn files_below(root: &Path) -> (Vec<PathBuf>, u64) {
    let (mut files, mut unreadable, mut pending) = (Vec::new(), 0, vec![root.to_path_buf()]);
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            unreadable += 1;
            continue;
        };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(entry.path()),
                Ok(kind) if kind.is_file() => files.push(entry.path()),
                _ => {}
            }
        }
    }
    (files, unreadable)
}

/// Narrows down which of `files` are open by halving the list.
fn find_open(files: &[PathBuf], open: &mut Vec<(PathBuf, BTreeSet<u32>)>) -> io::Result<()> {
    if files.is_empty() || open.len() >= MAX_FILES_SHOWN {
        return Ok(());
    }
    let users = restart_manager::users_of(files)?;
    if users.is_empty() {
        return Ok(());
    }
    if let [file] = files {
        open.push((file.clone(), users));
        return Ok(());
    }
    let (left, right) = files.split_at(files.len() / 2);
    find_open(left, open)?;
    find_open(right, open)
}

fn works_in(pid: u32, folder: &Path) -> bool {
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    pid != std::process::id()
        && process::current_dir(pid).is_some_and(|dir| lower(&dir).starts_with(lower(folder)))
}
