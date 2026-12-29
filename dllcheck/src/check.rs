//! Follows the DLLs a program needs, the way Windows does when starting it.

use crate::pe::{self, Image};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub enum Problem {
    Missing { dll: String, needed_by: String, optional: bool },
    WrongMachine { dll: String, needed_by: String, path: PathBuf, machine: u16, optional: bool },
    MissingFunctions { dll: String, needed_by: String, functions: Vec<String>, optional: bool },
}

pub struct Report {
    pub machine: u16,
    pub dotnet: bool,
    /// DLL names with their location, or None if built into Windows itself.
    pub found: BTreeMap<String, Option<PathBuf>>,
    pub problems: Vec<Problem>,
}

enum Location {
    BuiltIn,
    File(PathBuf, Image),
    WrongMachine(PathBuf, u16),
    Missing,
}

pub fn check(program: &Path) -> Result<Report, String> {
    let root = Image::open(program)?;
    let machine = root.machine;
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()));
    let system = windows.join(if machine == pe::X86 { "SysWOW64" } else { "System32" });
    let mut folders = vec![program.parent().unwrap_or(Path::new(".")).to_path_buf(), system, windows.clone()];
    folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));

    let mut report = Report { machine, dotnet: root.dotnet, found: BTreeMap::new(), problems: Vec::new() };
    let mut locations: HashMap<String, Location> = HashMap::new();
    let file_name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut pending = vec![(file_name(program), false, root.imports)];
    while let Some((needed_by, parent_optional, imports)) = pending.pop() {
        for import in imports {
            let key = import.dll.to_lowercase();
            let optional = parent_optional || import.delayed;
            let first_time = !locations.contains_key(&key);
            let location = locations.entry(key.clone()).or_insert_with(|| find(&key, &folders, machine));
            let (dll, needed_by) = (import.dll.clone(), needed_by.clone());
            match location {
                Location::BuiltIn => {
                    report.found.insert(key, None);
                }
                Location::Missing => report.problems.push(Problem::Missing { dll, needed_by, optional }),
                Location::WrongMachine(path, machine) => report.problems.push(Problem::WrongMachine {
                    dll,
                    needed_by,
                    path: path.clone(),
                    machine: *machine,
                    optional,
                }),
                Location::File(path, image) => {
                    report.found.insert(key.clone(), Some(path.clone()));
                    // Programs can ask for a newer comctl32 than the one in System32.
                    let functions = if key == "comctl32.dll" { Vec::new() } else { image.lacks(&import.functions) };
                    if !functions.is_empty() {
                        report.problems.push(Problem::MissingFunctions { dll, needed_by, functions, optional });
                    }
                    // What Windows' own DLLs need is Windows' business.
                    if first_time && !path.starts_with(&windows) {
                        pending.push((file_name(path), optional, std::mem::take(&mut image.imports)));
                    }
                }
            }
        }
    }
    Ok(report)
}

fn find(dll: &str, folders: &[PathBuf], machine: u16) -> Location {
    // API sets are names that Windows maps to its own DLLs.
    if dll.starts_with("api-ms-win-") || dll.starts_with("ext-ms-") {
        return Location::BuiltIn;
    }
    let mut wrong = None;
    for path in folders.iter().map(|f| f.join(dll)).filter(|p| p.is_file()) {
        match Image::open(&path) {
            Ok(image) if image.machine == machine => return Location::File(path, image),
            Ok(image) => wrong = wrong.or(Some((path, image.machine))),
            Err(_) => {}
        }
    }
    wrong.map_or(Location::Missing, |(path, machine)| Location::WrongMachine(path, machine))
}

/// Where a well-known DLL usually comes from.
pub fn hint(dll: &str) -> Option<&'static str> {
    let name = dll.to_lowercase();
    let starts = |list: &[&str]| list.iter().any(|start| name.starts_with(start));
    Some(if starts(&["vcruntime140d", "msvcp140d", "ucrtbased", "msvcr120d", "msvcp120d"]) {
        "This is for debug builds and comes only with Visual Studio; use a release build."
    } else if starts(&["vcruntime", "msvcp", "msvcr", "concrt", "vcomp", "mfc"]) {
        "Install the Microsoft Visual C++ Redistributable."
    } else if starts(&["libgcc", "libstdc++", "libwinpthread"]) {
        "This belongs to MinGW: copy it next to the program, or link it statically."
    } else if starts(&["d3dx9", "d3dx10", "d3dx11", "xinput1_3", "d3dcompiler_43", "xaudio2_7"]) {
        "Install the DirectX End-User Runtime."
    } else if starts(&["cudart", "cublas", "cudnn", "nvcuda"]) {
        "This belongs to NVIDIA CUDA; its version must match the one the program was built for."
    } else if starts(&["python3"]) {
        "Install that version of Python, or add its folder to PATH."
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_all_dlls_of_this_program() {
        let report = check(&std::env::current_exe().unwrap()).unwrap();
        assert!(report.problems.is_empty());
        assert!(report.found.contains_key("kernel32.dll"));
    }

    #[test]
    fn reports_a_missing_dll_and_function() {
        let folder = std::env::temp_dir().join(format!("dllcheck-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        // Rename an imported DLL and an imported function inside the file.
        let mut patch = |old: &[u8], new: &[u8]| {
            let mut found = false;
            for i in 0..bytes.len() - old.len() {
                if bytes[i..i + old.len()].eq_ignore_ascii_case(old) {
                    bytes[i..i + new.len()].copy_from_slice(new);
                    found = true;
                }
            }
            assert!(found);
        };
        patch(b"ntdll.dll\0", b"nxdll.dll\0");
        patch(b"GetLastError\0", b"GetLastErrox\0");
        let program = folder.join("broken.exe");
        std::fs::write(&program, bytes).unwrap();
        let report = check(&program);
        std::fs::remove_dir_all(&folder).unwrap();

        let problems = report.unwrap().problems;
        assert!(problems.iter().any(|p| matches!(p, Problem::Missing { dll, .. } if dll == "nxdll.dll")));
        assert!(problems.iter().any(
            |p| matches!(p, Problem::MissingFunctions { functions, .. } if functions == &["GetLastErrox"])
        ));
    }
}
