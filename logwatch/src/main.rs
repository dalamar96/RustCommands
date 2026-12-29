mod follow;
mod level;

use follow::Follower;
use level::Level;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use winkit::cli::{self, Args, Error};
use winkit::console::Paint;

const HELP: &str = "\
logwatch - follow log files with colors, filters and grouping

Usage: logwatch FILE... [options]

  -e, --errors      Show only errors and warnings
  -f, --find TEXT   Show only lines that contain TEXT (repeat for either-or)
  -x, --hide TEXT   Leave out lines that contain TEXT (can be repeated)
  -n, --lines N     Start with the last N lines (default: 10)
      --once        Go through the file(s) once and stop (default: all lines)
      --all         Do not group repeated lines
  -h, --help        Show this help
  -V, --version     Show the version

Upper and lower case are treated alike. Indented lines, such as stack traces,
stay with the line above them. Files may be missing, replaced or emptied while
being watched. Stop with Ctrl+C.";

const POLL: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Options {
    files: Vec<std::path::PathBuf>,
    errors: bool,
    find: Vec<String>,
    hide: Vec<String>,
    lines: Option<usize>,
    once: bool,
    all: bool,
}

fn main() -> ExitCode {
    cli::run("logwatch", env!("CARGO_PKG_VERSION"), HELP, run)
}

fn parse(mut args: Args) -> Result<Options, Error> {
    let mut options = Options::default();
    while let Some((text, arg)) = args.next() {
        match text.as_str() {
            "-e" | "--errors" => options.errors = true,
            "-f" | "--find" => options.find.push(args.text("-f")?.to_lowercase()),
            "-x" | "--hide" => options.hide.push(args.text("-x")?.to_lowercase()),
            "-n" | "--lines" => options.lines = Some(args.number("-n")?),
            "--once" => options.once = true,
            "--all" => options.all = true,
            flag if flag.starts_with('-') || flag == "/?" => return Err(cli::other_flag(flag)),
            _ => options.files.push(cli::to_path(arg)),
        }
    }
    if options.files.is_empty() {
        return Err(Error::Usage("FILE is missing".into()));
    }
    Ok(options)
}

fn run(args: Args) -> Result<u8, Error> {
    let options = parse(args)?;
    let lines = options.lines.unwrap_or(if options.once { usize::MAX } else { 10 });
    let mut out = BufWriter::new(io::stdout().lock());
    let mut sources = Vec::new();
    for path in &options.files {
        let follower = match Follower::open(path, lines) {
            Ok(follower) => follower,
            Err(e) if options.once || e.kind() != io::ErrorKind::NotFound => {
                return Err(Error::Failed(format!("cannot read '{}': {e}", path.display())));
            }
            Err(_) => {
                eprintln!("Waiting for '{}' to appear...", path.display());
                Follower::waiting(path)
            }
        };
        let label = if options.files.len() > 1 {
            format!("{}: ", path.file_name().unwrap_or_default().to_string_lossy())
        } else {
            String::new()
        };
        sources.push((follower, Printer::new(&options, label)));
    }

    loop {
        for (follower, printer) in &mut sources {
            let mut result = Ok(());
            let restarted = follower.poll(options.once, |line| {
                if result.is_ok() {
                    result = printer.line(line, &mut out);
                }
            });
            result?;
            match restarted {
                Ok(true) => eprintln!("('{}' was replaced or emptied; reading from its start)", follower.name()),
                Ok(false) => {}
                Err(e) if options.once => {
                    return Err(Error::Failed(format!("cannot read '{}': {e}", follower.name())));
                }
                // The file may be back in a moment, for example after rotation.
                Err(_) => {}
            }
            printer.idle(options.once, &mut out)?;
        }
        out.flush()?;
        if options.once {
            return Ok(0);
        }
        std::thread::sleep(POLL);
    }
}

/// Filters, groups and colors the lines of one file.
struct Printer<'a> {
    options: &'a Options,
    paint: Paint,
    label: String,
    /// Level of the last line that was not indented, and whether it was shown.
    current: (Level, bool),
    last_key: String,
    repeats: u32,
    last_line: Instant,
}

impl<'a> Printer<'a> {
    fn new(options: &'a Options, label: String) -> Self {
        Printer {
            options,
            paint: Paint::stdout(),
            label,
            current: (Level::Normal, false),
            last_key: String::new(),
            repeats: 0,
            last_line: Instant::now(),
        }
    }

    fn line(&mut self, line: &str, out: &mut impl Write) -> io::Result<()> {
        let lower = line.to_lowercase();
        let contains = |list: &[String]| list.iter().any(|text| lower.contains(text));
        let indented = line.starts_with([' ', '\t']) && !line.trim().is_empty();
        let level = if indented { self.current.0 } else { level::of(&lower) };
        let wanted = (self.options.find.is_empty() || contains(&self.options.find))
            && (!self.options.errors || matches!(level, Level::Error | Level::Warning));
        let show = (wanted || (indented && self.current.1)) && !contains(&self.options.hide);
        if !indented {
            self.current = (level, show);
        }
        if !show {
            return Ok(());
        }

        let key = without_time(line);
        if !self.options.all && key == self.last_key && !key.is_empty() {
            self.repeats += 1;
            self.last_line = Instant::now();
            return Ok(());
        }
        self.end_group(out)?;
        self.last_key = key.to_string();
        let text = match level {
            Level::Error => self.paint.red(line),
            Level::Warning => self.paint.yellow(line),
            Level::Debug => self.paint.dim(line),
            Level::Normal => line.to_string(),
        };
        writeln!(out, "{}{text}", self.paint.cyan(&self.label))
    }

    fn end_group(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.repeats > 0 {
            let text = format!("    (repeated {} more time(s))", self.repeats);
            writeln!(out, "{}{}", self.paint.cyan(&self.label), self.paint.dim(&text))?;
            self.repeats = 0;
        }
        Ok(())
    }

    /// Reports a group of repeated lines once it pauses, or right away if `end`.
    fn idle(&mut self, end: bool, out: &mut impl Write) -> io::Result<()> {
        if end || self.last_line.elapsed() > Duration::from_secs(1) { self.end_group(out) } else { Ok(()) }
    }
}

/// The line without a leading date and time, to recognize repeated messages.
fn without_time(line: &str) -> &str {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit() || " \t[](),.:;/-+|TZ".contains(c));
    if rest.is_empty() { line } else { rest }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(args: &[&str], lines: &[&str]) -> String {
        let options = parse(Args::new([&["file"], args].concat())).ok().unwrap();
        let mut printer = Printer::new(&options, String::new());
        printer.paint = Paint::off();
        let mut out = Vec::new();
        for line in lines {
            printer.line(line, &mut out).unwrap();
        }
        printer.idle(true, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn groups_repeats_that_differ_only_in_time() {
        let lines = ["2026-01-01T10:00:00Z ping", "2026-01-01T10:00:01Z ping", "2026-01-01T10:00:02Z pong"];
        assert_eq!(output(&[], &lines), format!("{}\n    (repeated 1 more time(s))\n{}\n", lines[0], lines[2]));
        assert_eq!(output(&["--all"], &lines), lines.join("\n") + "\n");
        assert_eq!(output(&[], &["1", "2"]), "1\n2\n");
    }

    #[test]
    fn filters_and_keeps_stack_traces() {
        let lines = ["INFO start", "ERROR broken", "   at main()", "INFO end", "   detail", "WARN odd"];
        assert_eq!(output(&["-e"], &lines), "ERROR broken\n   at main()\nWARN odd\n");
        assert_eq!(output(&["-f", "START", "-f", "odd"], &lines), "INFO start\nWARN odd\n");
        assert_eq!(output(&["-e", "-x", "odd"], &lines), "ERROR broken\n   at main()\n");
    }
}
