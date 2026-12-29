# RustCommands

Small Windows command line tools for finding out what is using your disk and
what your programs are doing. They run in cmd and PowerShell, are written in
Rust, and use no third-party crates.

| Command | Question it answers |
|---|---|
| [`dirsize`](#dirsize) | What is taking up space in this folder? |
| [`dirmap`](#dirmap) | The same, as a colored map in the terminal |
| [`portwho`](#portwho) | Which program is using this port? |
| [`wholocks`](#wholocks) | Which program has this file or folder open? |
| [`runstat`](#runstat) | How much time and memory did that take, and why did it crash? |
| [`logwatch`](#logwatch) | What is going wrong in this log right now? |
| [`dirwatch`](#dirwatch) | Which files are being changed in this folder? |
| [`dllcheck`](#dllcheck) | Why does this program not start? |
| [`dirdiff`](#dirdiff) | What is different between these two folders? |

## Install

You need 64-bit Windows and [Rust](https://rustup.rs) 1.88 or newer. The tools
are developed and tested on Windows 11.

Install the ones you want straight from GitHub:

```
cargo install --git https://github.com/dalamar96/RustCommands dirsize dirmap portwho wholocks runstat logwatch dirwatch dllcheck dirdiff
```

Or from a copy of this repository, one at a time:

```
git clone https://github.com/dalamar96/RustCommands
cd RustCommands
cargo install --path dirsize
```

To remove one: `cargo uninstall dirsize`

Every command has `--help` and `--version`. Set the environment variable
`NO_COLOR` to turn colors off; they are also off when output goes to a file or
another program.

## Disk space

### dirsize

Lists what is in a folder, largest first, with everything inside counted.

```
> dirsize C:\Windows -n 5
   13.5 GB   33.8%  [#######             ]  System32\
    9.0 GB   22.5%  [#####               ]  WinSxS\
    8.5 GB   21.4%  [####                ]  Installer\
    3.5 GB    8.8%  [##                  ]  assembly\
    1.2 GB    3.1%  [#                   ]  SysWOW64\
... and 111 more (use -n 0 to show all)

   40.0 GB  total in C:\Windows
```

| Option | Meaning |
|---|---|
| `PATH` | Folder to measure (default: current folder) |
| `-n`, `--top N` | Show only the N largest items (default: 20, 0 = all) |

### dirmap

Draws a treemap: the bigger an area, the more space it uses. Colors show the
type of file, and a legend below adds up each type. The map fills the window,
so a larger window shows more detail.

```
dirmap                    map the current folder
dirmap C:\                map a whole drive
dirmap C:\Users -d 4      label folders four levels deep
```

Without colors, it uses letters:

```
> dirmap C:\Windows --plain -W 76 -H 8
System32\        13.5 GB  WinSxS\  9.0 GB  Installer\      assemb~  PC.I ZZZ
DriverStore\    PPBBPPPPP PPPPPP.PPPZZPPCP PPPPPPPPPPPPPPP Native~  PPPP ZZZ
PPPPPPBPPPPPPBBBPPPPPPPPP BBPPPPPP.PCPPPPP PPPPPPPPPPPPPPP PPPPPPPP P.CP ZZZ
PPPBBB.PPPPPPPPPCC....PB. PPPPPPPPPPPPPPPC PPPPPPPP.PPPPPP PPPPPPPP .... ZZZ
PPPPPPPBPB.BBBBBPPPP.PPPP BBPP.PPPPPPPPPPP PPPPPPPPPPPPPPP PPPPPPPP .... ZZZ
PPPPPPPPPPPPPPPPP.PPPPPPP ...C.PPPPPPPPPPP PPPPPPPPPPPPPPP PPPPPPPP PPP.....
..PPPPPPPBPPPPPPZPPPPPPPP ....PPPP.PPPPPPP PPPPPPPPPPPPPPP SysWOW~  PPP..BIP
PPPPPPPBPPPPPPPP.PPPPPPP. PPPPPPPPPPPPPPPP PPPPPPPPPPPPPPP PPPPPPPP ........

40.0 GB in C:\Windows
P= Programs 32.6 GB  .= Other 3.9 GB  B= Data 1.7 GB  Z= Archives 1.2 GB
C= Code 336.9 MB  I= Images 146.1 MB  D= Documents 136.8 MB
A= Audio 23.8 MB  V= Video 15.4 MB
```

| Option | Meaning |
|---|---|
| `PATH` | Folder to map (default: current folder) |
| `-d`, `--depth N` | Levels of folders to label (default: 2) |
| `-W`, `--width N` | Width in columns (default: fit the window) |
| `-H`, `--height N` | Height in rows (default: fit the window) |
| `--color` | Use colors even when output is redirected |
| `--plain` | Use letters instead of colors |

### How space is counted

Both tools use all processor cores and count what files really take up:

- **Hard links:** a file with several names is counted once, under the name
  that sorts first. This matters most in `C:\Windows`.
- **Sparse and compressed files:** these count as the space they use on disk,
  not their apparent size. A mostly empty virtual disk can claim hundreds of
  gigabytes while using only a few.
- **Links to other folders** are not followed.
- Folders that cannot be read are skipped, and a note says how many. An
  administrator terminal can read more of them.

Totals can still differ somewhat from what Windows reports for a drive.

## Debugging

### portwho

Shows which program is using a port, with its path, user and age.

```
> portwho 3000
Port 3000:
  node.exe  pid 1234  PC\me  started 2 h ago
    C:\Program Files\nodejs\node.exe
    TCP 127.0.0.1:3000 listening
```

```
portwho                   list all open ports
portwho 3000 8080         look up several
portwho 3000 --kill       offer to stop the program
```

| Option | Meaning |
|---|---|
| `PORT...` | Ports to look up (default: list all open ports) |
| `-k`, `--kill` | Offer to stop the programs that hold the ports |
| `-y`, `--yes` | With `--kill`: stop them without asking |

Exit code: 0 = in use, 1 = not in use, 2 = error.

### wholocks

Shows which programs keep you from deleting, renaming or rebuilding something.

```
> wholocks work
work:
  python.exe  pid 1234  PC\me  started 5 min ago
    C:\Python311\python.exe
    has open: sub\held.log
    is working in this folder
```

For a folder, everything inside is checked. Programs that merely work in it,
such as a terminal, are shown too, because they also block it.

| Option | Meaning |
|---|---|
| `PATH...` | Files or folders to check |
| `-k`, `--kill` | Offer to stop the programs that are found |
| `-y`, `--yes` | With `--kill`: stop them without asking |

Exit code: 0 = something is using it, 1 = nothing found, 2 = error.

> **Careful with `--kill`:** stopping a program loses its unsaved work.
> `portwho` and `wholocks` ask first unless you add `-y`, and refuse to stop
> processes that Windows cannot run without.

### runstat

Runs a program and reports what it used, including programs it started.

```
> runstat myapp.exe --input data.csv

  Time       703.1 ms
  CPU time   4.97 s  (7.1 cores busy on average)
  Memory     63.0 MB at its peak
  Read       0 B  in 0 operations
  Written    184 B  in 4 operations
  Exit code  0xC0000005  access violation: used memory that is not its own
```

Common Windows crash codes are explained. Reads and writes include everything
the program does, not only the disk.

| Option | Meaning |
|---|---|
| `-n`, `--runs N` | Run it N times; also show the fastest, average and slowest |

Options for `runstat` go before the program name. For commands that are built
into cmd, use `runstat cmd /c dir`. The report goes to stderr, so the program's
own output can still be piped, and the program's exit code is passed on.

### logwatch

Follows log files as they grow. Errors are red, warnings yellow, and repeated
messages are grouped even if their timestamps differ.

```
> logwatch app.log
2026-01-01 10:00:01 ERROR boom
2026-01-01 10:00:01 ping
    (repeated 3 more time(s))
```

```
logwatch app.log -e             only errors and warnings
logwatch app.log web.log        several files at once
logwatch app.log -f user -x ping
logwatch app.log --once -e      check the whole file, then stop
```

| Option | Meaning |
|---|---|
| `FILE...` | Files to follow; they may not exist yet |
| `-e`, `--errors` | Show only errors and warnings |
| `-f`, `--find TEXT` | Show only lines with TEXT (repeat for either-or) |
| `-x`, `--hide TEXT` | Leave out lines with TEXT (can be repeated) |
| `-n`, `--lines N` | Start with the last N lines (default: 10) |
| `--once` | Go through the files once and stop (default: all lines) |
| `--all` | Do not group repeated lines |

Upper and lower case are treated alike, and stack traces stay with their error.
Files can be replaced or emptied while being watched. UTF-8 and the UTF-16
that Windows PowerShell writes are both understood. The seriousness of a line
is guessed from the words in it, so it can be wrong at times.

### dirwatch

Shows files being created, changed, renamed and deleted, as it happens.

```
> dirwatch project -x target
17:34:01  created   notes.txt  2 B
17:34:03  renamed   notes.txt -> ideas.txt  2 B
17:34:03  temp      t.tmp (created and deleted again)
17:34:04  modified  src\main.rs  4.7 KB
17:34:05  deleted   old.txt
```

| Option | Meaning |
|---|---|
| `PATH` | Folder to watch, with everything in it (default: current folder) |
| `-f`, `--find TEXT` | Show only paths with TEXT (repeat for either-or) |
| `-x`, `--hide TEXT` | Leave out paths with TEXT (can be repeated) |
| `-t`, `--time N` | Stop after N seconds (default: until Ctrl+C) |

Windows does not tell which program made a change. If the file is still open,
`wholocks` can.

### dllcheck

Finds out why a program does not start: missing DLLs, 32-bit and 64-bit
mix-ups, and DLLs that are too old or too new and lack a needed function.

```
> dllcheck myapp.exe
C:\apps\myapp.exe (64-bit)
  MISSING  VCRUNTIME140.dll  (needed by myapp.exe)
    Install the Microsoft Visual C++ Redistributable.
```

| Option | Meaning |
|---|---|
| `FILE` | Program or DLL to check; programs in `PATH` work by name |
| `-a`, `--all` | List every DLL and where it was found |

Exit code: 0 = no problem found, 1 = something is wrong, 2 = error.

DLLs that a program looks for only while it runs, such as plugins and most of
.NET, cannot be checked.

### dirdiff

Compares two folders, for example two builds or a backup.

```
> dirdiff old new -x target
~ Cargo.toml  (143 B -> 166 B)
+ src\cli.rs  (3.7 KB)
- src\scan.rs  (8.9 KB)

1 file(s) added, 1 removed, 1 changed, 12 the same
```

`+` is only in the new folder, `-` only in the old one, and `~` is different.

| Option | Meaning |
|---|---|
| `OLD NEW` | The folders to compare |
| `-x`, `--skip NAME` | Leave out files and folders with this name (can be repeated) |
| `-a`, `--all` | List every file in folders that are only on one side |
| `--full` | Read all files, even if size and time are the same (slower) |

Files with the same size and modified time count as equal unless `--full` is
used. If only the times differ, the contents are compared.

Exit code: 0 = no differences, 1 = differences, 2 = error, or something could
not be read.

## Code

Each command is its own Cargo project. Two libraries hold what they share:

| Library | Contents | Used by |
|---|---|---|
| [`dirscan`](dirscan) | Fast folder scanning, sizes on disk, size formatting | `dirsize`, `dirmap`, `runstat`, `dirwatch`, `dirdiff` |
| [`winkit`](winkit) | Process details, colors, argument handling | all commands under *Debugging* |

Run `cargo test` inside a project's folder to test it. After changing a
library, reinstall the commands that use it.

## License

[MIT](LICENSE)
