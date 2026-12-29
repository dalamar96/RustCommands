mod changes;
mod events;

use changes::{Change, Kind};
use dirscan::human_size;
use events::Event;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use winkit::cli::{self, Args, Error};
use winkit::console::{clock, Paint};

const HELP: &str = "\
dirwatch - show file changes in a folder as they happen

Usage: dirwatch [PATH] [options]

  PATH            Folder to watch, with everything in it (default: current)
  -f, --find TEXT Show only paths that contain TEXT (repeat for either-or)
  -x, --hide TEXT Leave out paths that contain TEXT (can be repeated)
  -t, --time N    Stop after N seconds (default: until Ctrl+C)
  -h, --help      Show this help
  -V, --version   Show the version

Changes to one file within a moment are combined into one line. Windows does
not tell which program made a change; for files still in use, try: wholocks";

/// How long to collect changes before showing them.
const COLLECT: Duration = Duration::from_millis(200);
/// A file that is written all the time is shown only this often.
const MODIFIED_AGAIN: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    cli::run("dirwatch", env!("CARGO_PKG_VERSION"), HELP, run)
}

#[derive(Default)]
struct Options {
    path: Option<PathBuf>,
    find: Vec<String>,
    hide: Vec<String>,
    seconds: Option<u64>,
}

fn parse(mut args: Args) -> Result<Options, Error> {
    let mut options = Options::default();
    while let Some((text, arg)) = args.next() {
        match text.as_str() {
            "-f" | "--find" => options.find.push(args.text("-f")?.to_lowercase()),
            "-x" | "--hide" => options.hide.push(args.text("-x")?.to_lowercase()),
            "-t" | "--time" => options.seconds = Some(args.number("-t")?),
            flag if flag.starts_with('-') || flag == "/?" => return Err(cli::other_flag(flag)),
            _ if options.path.is_some() => return Err(Error::Usage("only one PATH is allowed".into())),
            _ => options.path = Some(cli::to_path(arg)),
        }
    }
    Ok(options)
}

fn run(args: Args) -> Result<u8, Error> {
    let options = parse(args)?;
    let root = options.path.clone().unwrap_or_else(|| ".".into());
    let fail = |e: io::Error| Error::Failed(format!("cannot watch '{}': {e}", root.display()));
    let folder = events::open(&root).map_err(fail)?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || events::read_all(&folder, &sender));
    eprintln!("Watching '{}'. Stop with Ctrl+C.", root.display());

    let end = options.seconds.and_then(|s| Instant::now().checked_add(Duration::from_secs(s)));
    let mut view = View { root: &root, options: &options, paint: Paint::stdout(), last_modified: HashMap::new() };
    let mut pending: Vec<Change> = Vec::new();
    let mut show_at: Option<Instant> = None;
    loop {
        let wake = [end, show_at].into_iter().flatten().min();
        // Without a deadline, waiting for an hour at a time does no harm.
        let wait = wake.map_or(Duration::from_secs(3600), |t| t.saturating_duration_since(Instant::now()));
        match receiver.recv_timeout(wait) {
            Ok(Event::Changes(list)) => {
                for (action, path) in list {
                    changes::add(&mut pending, action, path);
                }
                show_at.get_or_insert_with(|| Instant::now() + COLLECT);
            }
            Ok(Event::Lost) => eprintln!("(too much at once; some changes were missed)"),
            Ok(Event::Failed(e)) => {
                view.show(std::mem::take(&mut pending))?;
                return Err(Error::Failed(format!("stopped watching '{}': {e}", root.display())));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Failed("stopped unexpectedly".into())),
        }
        let now = Instant::now();
        let ended = end.is_some_and(|t| now >= t);
        if ended || show_at.is_some_and(|t| now >= t) {
            view.show(std::mem::take(&mut pending))?;
            show_at = None;
        }
        if ended {
            return Ok(0);
        }
    }
}

struct View<'a> {
    root: &'a Path,
    options: &'a Options,
    paint: Paint,
    last_modified: HashMap<String, Instant>,
}

impl View<'_> {
    fn show(&mut self, changes: Vec<Change>) -> io::Result<()> {
        let mut out = io::stdout().lock();
        let now = Instant::now();
        self.last_modified.retain(|_, shown| now.duration_since(*shown) < MODIFIED_AGAIN);
        for Change { kind, path } in changes {
            if !self.wanted(&path) {
                continue;
            }
            let meta = std::fs::symlink_metadata(self.root.join(&path)).ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            if kind == Kind::Modified {
                // For a folder, this only repeats that something in it changed.
                if is_dir || self.last_modified.contains_key(&path) {
                    continue;
                }
                self.last_modified.insert(path.clone(), now);
            }
            let label = match &kind {
                Kind::Created => self.paint.green("created "),
                Kind::Modified => self.paint.yellow("modified"),
                Kind::Replaced => self.paint.yellow("replaced"),
                Kind::Deleted => self.paint.red("deleted "),
                Kind::Brief => self.paint.dim("temp    "),
                Kind::Renamed(_) => self.paint.cyan("renamed "),
            };
            let name = match &kind {
                Kind::Renamed(from) => format!("{from} -> {path}"),
                Kind::Brief => format!("{path} (created and deleted again)"),
                _ => path,
            };
            let detail = match meta {
                Some(_) if is_dir => "\\".to_string(),
                Some(m) => self.paint.dim(&format!("  {}", human_size(m.len()))),
                None => String::new(),
            };
            writeln!(out, "{}  {label}  {name}{detail}", self.paint.dim(&clock()))?;
        }
        out.flush()
    }

    fn wanted(&self, path: &str) -> bool {
        let lower = path.to_lowercase();
        let contains = |list: &[String]| list.iter().any(|text| lower.contains(text));
        (self.options.find.is_empty() || contains(&self.options.find)) && !contains(&self.options.hide)
    }
}
