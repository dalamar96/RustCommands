mod sockets;

use sockets::Socket;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::process::ExitCode;
use winkit::cli::{self, Args, Error};
use winkit::console::Paint;
use winkit::process::{self, Process};

const HELP: &str = "\
portwho - show which program is using a network port

Usage: portwho [PORT...] [options]

  PORT           Port number(s) to look up (default: list all open ports)
  -k, --kill     Offer to stop the programs that hold the port(s)
  -y, --yes      With --kill: stop them without asking
  -h, --help     Show this help
  -V, --version  Show the version

Exit code: 0 = port in use, 1 = nothing is using it, 2 = error.";

#[derive(Default)]
struct Options {
    ports: Vec<u16>,
    kill: bool,
    yes: bool,
}

fn main() -> ExitCode {
    cli::run("portwho", env!("CARGO_PKG_VERSION"), HELP, run)
}

fn parse(args: Args) -> Result<Options, Error> {
    let mut options = Options::default();
    for (text, _) in args {
        match text.as_str() {
            "-k" | "--kill" => options.kill = true,
            "-y" | "--yes" => options.yes = true,
            flag if flag.starts_with(['-', '/']) => return Err(cli::other_flag(flag)),
            // Also accept the ":3000" and "localhost:3000" that error messages show.
            _ => match text.rsplit(':').next().unwrap_or_default().parse() {
                Ok(port) if port > 0 => options.ports.push(port),
                _ => return Err(Error::Usage(format!("'{text}' is not a port (1 to 65535)"))),
            },
        }
    }
    if options.kill && options.ports.is_empty() {
        return Err(Error::Usage("--kill needs a PORT".into()));
    }
    Ok(options)
}

fn run(args: Args) -> Result<u8, Error> {
    let options = parse(args)?;
    let sockets = sockets::all().map_err(|e| Error::Failed(format!("cannot list ports: {e}")))?;
    if options.ports.is_empty() { list_all(&sockets) } else { look_up(&options, &sockets) }
}

fn list_all(sockets: &[Socket]) -> Result<u8, Error> {
    let paint = Paint::stdout();
    let names = process::names();
    let mut out = io::stdout().lock();
    // The same program often holds a port on several addresses.
    let mut rows: BTreeMap<(u16, &str, u32), Vec<String>> = BTreeMap::new();
    for s in sockets.iter().filter(|s| s.holds_port()) {
        rows.entry((s.local.port(), s.protocol, s.pid)).or_default().push(s.local.ip().to_string());
    }
    writeln!(out, "{}", paint.dim(" PORT  PROTO     PID  PROGRAM                   ADDRESSES"))?;
    for ((port, protocol, pid), addresses) in rows {
        let name = Process::new(pid, &names).name;
        writeln!(out, "{port:>5}  {protocol:<5}  {pid:>6}  {name:<24}  {}", paint.dim(&addresses.join(", ")))?;
    }
    Ok(0)
}

fn look_up(options: &Options, sockets: &[Socket]) -> Result<u8, Error> {
    let paint = Paint::stdout();
    let names = process::names();
    let mut out = io::stdout().lock();
    let mut holders: Vec<Process> = Vec::new();
    let mut unused = false;

    for &port in &options.ports {
        let mut by_pid: BTreeMap<u32, Vec<&Socket>> = BTreeMap::new();
        for socket in sockets.iter().filter(|s| s.local.port() == port) {
            by_pid.entry(socket.pid).or_default().push(socket);
        }
        if by_pid.is_empty() {
            unused = true;
            writeln!(out, "Port {port}: {}", paint.green("not in use"))?;
            continue;
        }
        writeln!(out, "Port {port}:")?;
        for (pid, sockets) in by_pid {
            let process = Process::new(pid, &names);
            writeln!(out, "  {}", process.summary(paint))?;
            if let Some(path) = &process.path {
                writeln!(out, "    {}", path.display())?;
            }
            for socket in sockets.iter().filter(|s| s.holds_port()) {
                writeln!(out, "    {} {} {}", socket.protocol, socket.local, paint.yellow(socket.state))?;
            }
            let mut connections: BTreeMap<&str, u32> = BTreeMap::new();
            for socket in sockets.iter().filter(|s| !s.holds_port()) {
                *connections.entry(socket.state).or_default() += 1;
            }
            for (state, count) in connections {
                writeln!(out, "    {count} connection(s) {state}")?;
            }
            if pid == 4 {
                writeln!(out, "    Windows holds this port for a service; for web ports, that is often IIS.")?;
            }
            if sockets.iter().any(|s| s.holds_port()) && !holders.iter().any(|h| h.pid == pid) {
                holders.push(process);
            }
        }
    }
    out.flush()?;
    drop(out);

    if options.kill && !process::stop_all(&holders, options.yes) {
        return Err(Error::Failed("not every program was stopped".into()));
    }
    Ok(unused as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ports() {
        let ports = |list: &[&str]| parse(Args::new(list)).ok().map(|o| o.ports);
        assert_eq!(ports(&["3000", ":80", "localhost:8080"]), Some(vec![3000, 80, 8080]));
        assert_eq!(ports(&["0"]), None);
        assert_eq!(ports(&["70000"]), None);
        assert_eq!(ports(&["--kill"]), None);
    }
}
