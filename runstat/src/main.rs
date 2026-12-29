mod job;

use dirscan::human_size;
use job::{Job, Usage};
use std::ffi::{OsStr, OsString};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};
use winkit::cli::{self, Args, Error};
use winkit::console::Paint;

const HELP: &str = "\
runstat - run a program and report time, memory, disk use and exit code

Usage: runstat [-n COUNT] PROGRAM [ARGUMENTS...]

  -n, --runs N   Run it N times and also show the fastest, average and slowest
  -h, --help     Show this help
  -V, --version  Show the version

Programs started by PROGRAM are included. Options for runstat go before
PROGRAM. For commands built into cmd, use: runstat cmd /c dir

The report goes to stderr, so the program's own output can still be piped.
The exit code is that of the program (of the first failed run, if any).";

fn main() -> ExitCode {
    cli::run("runstat", env!("CARGO_PKG_VERSION"), HELP, run)
}

fn parse(mut args: Args) -> Result<(u32, OsString, Vec<OsString>), Error> {
    let mut runs = 1;
    while let Some((text, arg)) = args.next() {
        match text.as_str() {
            "-n" | "--runs" => runs = args.number("-n")?,
            flag if flag.starts_with('-') || flag == "/?" => return Err(cli::other_flag(flag)),
            _ if runs == 0 => return Err(Error::Usage("-n must be at least 1".into())),
            _ => return Ok((runs, arg, args.rest())),
        }
    }
    Err(Error::Usage("PROGRAM is missing".into()))
}

fn run(args: Args) -> Result<u8, Error> {
    let (runs, program, arguments) = parse(args)?;
    let paint = Paint::stderr();
    let resolved = find_script(&program).unwrap_or_else(|| PathBuf::from(&program));
    job::keep_running_on_ctrl_c();

    let (mut times, mut first_failure) = (Vec::new(), 0);
    for number in 1..=runs {
        let fail = |e: std::io::Error| Error::Failed(format!("cannot run '{}': {e}", program.to_string_lossy()));
        let job = Job::new().map_err(fail)?;
        let started = Instant::now();
        let mut child =
            Command::new(&resolved).args(&arguments).creation_flags(job::CREATE_SUSPENDED).spawn().map_err(fail)?;
        if let Err(e) = job.adopt_and_resume(&child) {
            let _ = child.kill();
            return Err(fail(e));
        }
        let status = child.wait().map_err(fail)?;
        let elapsed = started.elapsed();
        let usage = job.usage().map_err(fail)?;
        let code = status.code().unwrap_or(1) as u32; // Windows always has a code
        times.push(elapsed);
        if first_failure == 0 {
            first_failure = code;
        }
        if runs > 1 {
            eprintln!("\n{}", paint.bold(&format!("Run {number} of {runs}")));
        } else {
            eprintln!();
        }
        report(paint, elapsed, &usage, code);
    }
    if runs > 1 {
        let total: Duration = times.iter().sum();
        eprintln!("\n{}", paint.bold("Time over all runs"));
        eprintln!("  Fastest    {}", duration(*times.iter().min().unwrap()));
        eprintln!("  Average    {}", duration(total / runs));
        eprintln!("  Slowest    {}", duration(*times.iter().max().unwrap()));
    }
    // Exit codes are 32-bit on Windows, more than ExitCode can hold.
    std::process::exit(first_failure as i32)
}

fn report(paint: Paint, elapsed: Duration, usage: &Usage, code: u32) {
    let cpu = usage.user + usage.kernel;
    let cores = cpu.as_secs_f64() / elapsed.as_secs_f64().max(1e-9);
    eprintln!("  Time       {}", paint.cyan(&duration(elapsed)));
    eprintln!("  CPU time   {}  ({cores:.1} cores busy on average)", duration(cpu));
    eprintln!("  Memory     {} at its peak", human_size(usage.peak_memory));
    eprintln!("  Read       {}  in {} operations", human_size(usage.read_bytes), usage.read_count);
    eprintln!("  Written    {}  in {} operations", human_size(usage.written_bytes), usage.write_count);
    if usage.processes > 1 {
        eprintln!("  Processes  {}", usage.processes);
    }
    let text = if code > 0xffff { format!("0x{code:08X}") } else { code.to_string() };
    let text = match explain(code) {
        Some(meaning) => format!("{text}  {meaning}"),
        None => text,
    };
    eprintln!("  Exit code  {}", if code == 0 { paint.green(&text) } else { paint.red(&text) });
    if usage.still_running > 0 {
        eprintln!("  {}", paint.yellow(&format!("{} process(es) it started are still running", usage.still_running)));
    }
}

fn explain(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => "success",
        101 => "(for Rust programs: a panic)",
        9009 => "(from cmd: command not found)",
        0x8000_0003 => "breakpoint hit (often a failed assertion)",
        0xC000_0005 => "access violation: used memory that is not its own",
        0xC000_0017 => "out of memory",
        0xC000_001D => "illegal instruction: built for a newer CPU, or corrupted",
        0xC000_007B => "wrong kind of DLL, such as 32-bit in a 64-bit program; try: dllcheck",
        0xC000_0094 => "integer division by zero",
        0xC000_00FD => "stack overflow, often endless recursion",
        0xC000_0135 => "a DLL is missing; try: dllcheck",
        0xC000_0139 => "a DLL is the wrong version, a function is missing; try: dllcheck",
        0xC000_013A => "stopped with Ctrl+C",
        0xC000_0142 => "a DLL failed to start up",
        0xC000_0374 => "heap corruption: wrote past the end of memory, or freed it twice",
        0xC000_0409 => "aborted itself: a failed safety check or an unrecoverable error",
        0xE043_4352 => "unhandled .NET exception",
        0xE06D_7363 => "unhandled C++ exception",
        _ => return None,
    })
}

fn duration(time: Duration) -> String {
    let seconds = time.as_secs_f64();
    if seconds < 1.0 {
        format!("{:.1} ms", seconds * 1000.0)
    } else if seconds < 60.0 {
        format!("{seconds:.2} s")
    } else {
        format!("{} min {:.1} s", time.as_secs() / 60, seconds % 60.0)
    }
}

/// Windows only finds .exe files by itself. Tools such as npm are .cmd scripts.
fn find_script(program: &OsStr) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.extension().is_some() {
        return None;
    }
    let folders: Vec<PathBuf> = if path.components().count() > 1 {
        vec![PathBuf::new()]
    } else {
        std::env::split_paths(&std::env::var_os("PATH")?).collect()
    };
    for folder in folders {
        for extension in ["exe", "cmd", "bat"] {
            let candidate = folder.join(path).with_extension(extension);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_the_programs_arguments_alone() {
        let (runs, program, rest) = parse(Args::new(["-n", "3", "cargo", "-n", "--help"])).ok().unwrap();
        assert_eq!((runs, program), (3, "cargo".into()));
        assert_eq!(rest, ["-n", "--help"]);
        assert!(parse(Args::new(["-n", "0", "x"])).is_err());
        assert!(parse(Args::new(Vec::<String>::new())).is_err());
    }

    #[test]
    fn formats_durations() {
        assert_eq!(duration(Duration::from_micros(1500)), "1.5 ms");
        assert_eq!(duration(Duration::from_millis(2340)), "2.34 s");
        assert_eq!(duration(Duration::from_millis(61_500)), "1 min 1.5 s");
    }
}
