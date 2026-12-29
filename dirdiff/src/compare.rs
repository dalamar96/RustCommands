//! Finds the differences between two folders.
//!
//! This does not use dirscan, which measures space on disk: there, a file with
//! several hard links has size 0 under all names but one.

use crate::Options;
use dirscan::human_size;
use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub enum Difference {
    OneSided { path: String, in_new: bool, files: u64, size: u64, is_dir: bool },
    Changed { path: String, detail: String },
}

impl Difference {
    pub fn path(&self) -> &str {
        match self {
            Difference::OneSided { path, .. } | Difference::Changed { path, .. } => path,
        }
    }
}

#[derive(Default)]
pub struct Comparison {
    pub differences: Vec<Difference>,
    pub same: u64,
    pub unreadable: Vec<String>,
}

struct Entry {
    path: PathBuf,
    name: String,
    meta: Metadata,
}

pub fn compare(old: &Path, new: &Path, options: &Options) -> Comparison {
    let mut result = Comparison::default();
    let mut pending = vec![(old.to_path_buf(), new.to_path_buf(), String::new())];
    while let Some((old_dir, new_dir, prefix)) = pending.pop() {
        let (Some(old_list), Some(mut new_list)) =
            (list(&old_dir, options, &mut result), list(&new_dir, options, &mut result))
        else {
            continue; // comparing with an unreadable folder would list everything
        };
        for (key, a) in old_list {
            let Some(b) = new_list.remove(&key) else {
                one_sided(a, false, &prefix, options, &mut result);
                continue;
            };
            let path = format!("{prefix}{}", b.name);
            if a.meta.is_dir() && b.meta.is_dir() {
                pending.push((a.path, b.path, path + "\\"));
                continue;
            }
            match difference(&a, &b, options.full) {
                Ok(None) => result.same += 1,
                Ok(Some(detail)) => result.differences.push(Difference::Changed { path, detail }),
                Err(e) => result.unreadable.push(format!("{path}: {e}")),
            }
        }
        for b in new_list.into_values() {
            one_sided(b, true, &prefix, options, &mut result);
        }
    }
    result
}

/// Entries of a folder by lower-case name, as Windows ignores case.
fn list(folder: &Path, options: &Options, result: &mut Comparison) -> Option<BTreeMap<String, Entry>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) => {
            result.unreadable.push(format!("{}: {e}", folder.display()));
            return None;
        }
    };
    let mut list = BTreeMap::new();
    for entry in entries {
        match entry.and_then(|e| Ok((e.metadata()?, e))) {
            Ok((meta, e)) => {
                let name = e.file_name().to_string_lossy().into_owned();
                let key = name.to_lowercase();
                if !options.skip.contains(&key) {
                    list.insert(key, Entry { path: e.path(), name, meta });
                }
            }
            Err(e) => result.unreadable.push(format!("{}: {e}", folder.display())),
        }
    }
    Some(list)
}

/// Reports an entry that exists on one side only, folders as a single line
/// unless every file is wanted.
fn one_sided(entry: Entry, in_new: bool, prefix: &str, options: &Options, result: &mut Comparison) {
    let path = format!("{prefix}{}", entry.name);
    if !entry.meta.is_dir() {
        let size = entry.meta.len();
        result.differences.push(Difference::OneSided { path, in_new, files: 1, size, is_dir: false });
        return;
    }
    let (mut files, mut size) = (0, 0);
    let mut pending = vec![(entry.path, format!("{path}\\"))];
    while let Some((folder, prefix)) = pending.pop() {
        for child in list(&folder, options, result).into_iter().flat_map(BTreeMap::into_values) {
            if child.meta.is_dir() {
                pending.push((child.path, format!("{prefix}{}\\", child.name)));
                continue;
            }
            files += 1;
            size += child.meta.len();
            if options.all {
                let (path, size) = (format!("{prefix}{}", child.name), child.meta.len());
                result.differences.push(Difference::OneSided { path, in_new, files: 1, size, is_dir: false });
            }
        }
    }
    if !options.all || files == 0 {
        result.differences.push(Difference::OneSided { path, in_new, files, size, is_dir: true });
    }
}

/// Describes how two entries differ, or None if they are the same.
fn difference(a: &Entry, b: &Entry, full: bool) -> io::Result<Option<String>> {
    let kind = |m: &Metadata| {
        if m.is_dir() {
            "folder"
        } else if m.is_symlink() {
            "link"
        } else {
            "file"
        }
    };
    let (kind_a, kind_b) = (kind(&a.meta), kind(&b.meta));
    if kind_a != kind_b {
        return Ok(Some(format!("was a {kind_a}, now a {kind_b}")));
    }
    if kind_a == "link" {
        let same = fs::read_link(&a.path)? == fs::read_link(&b.path)?;
        return Ok((!same).then(|| "link to another place".into()));
    }
    let same_time = a.meta.modified()? == b.meta.modified()?;
    if !full && same_time && a.meta.len() == b.meta.len() {
        return Ok(None);
    }
    // Folder listings can be outdated, so ask the files themselves.
    let (size_a, size_b) = (fs::metadata(&a.path)?.len(), fs::metadata(&b.path)?.len());
    if size_a != size_b {
        return Ok(Some(format!("{} -> {}", exact(size_a, size_b), exact(size_b, size_a))));
    }
    let same = same_content(&a.path, &b.path)?;
    Ok((!same).then(|| format!("same size, {}, other content", human_size(size_a))))
}

/// Falls back to bytes if two sizes would look the same.
fn exact(size: u64, other: u64) -> String {
    if human_size(size) == human_size(other) { format!("{size} bytes") } else { human_size(size) }
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    const CHUNK: u64 = 256 * 1024;
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut buffer_a, mut buffer_b) = (Vec::new(), Vec::new());
    loop {
        buffer_a.clear();
        buffer_b.clear();
        a.by_ref().take(CHUNK).read_to_end(&mut buffer_a)?;
        b.by_ref().take(CHUNK).read_to_end(&mut buffer_b)?;
        if buffer_a != buffer_b {
            return Ok(false);
        }
        if buffer_a.is_empty() {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn finds_all_kinds_of_differences() {
        let root = std::env::temp_dir().join(format!("dirdiff-{}", std::process::id()));
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let write = |path: &str, content: &str, seconds: u64| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(time + Duration::from_secs(seconds)).unwrap();
        };
        for side in ["old", "new"] {
            write(&format!("{side}/same"), "x", 0);
            write(&format!("{side}/skipped/file"), side, 0);
        }
        write("old/touched", "abc", 0);
        write("new/TOUCHED", "abc", 5);
        write("old/sub/content", "abc", 0);
        write("new/sub/content", "abd", 5);
        write("old/size", "abc", 0);
        write("new/size", "abcd", 0);
        write("old/hidden", "abc", 0);
        write("new/hidden", "abd", 0);
        write("old/gone", "abc", 0);
        write("new/extra/deep/one", "abc", 0);
        write("new/extra/two", "abc", 0);

        let run = |full, all| {
            let options = Options { skip: ["skipped".to_string()].into(), all, full };
            let result = compare(&root.join("old"), &root.join("new"), &options);
            assert!(result.unreadable.is_empty());
            let mut list: Vec<String> = result
                .differences
                .iter()
                .map(|d| match d {
                    Difference::Changed { path, .. } => format!("~{path}"),
                    Difference::OneSided { path, in_new, files, .. } => {
                        format!("{}{path} {files}", if *in_new { '+' } else { '-' })
                    }
                })
                .collect();
            list.sort();
            (list, result.same)
        };
        let quick = run(false, false);
        let full = run(true, false);
        let all = run(false, true);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(quick, (["+extra 2", "-gone 1", "~size", "~sub\\content"].map(String::from).to_vec(), 3));
        assert_eq!(full.0, ["+extra 2", "-gone 1", "~hidden", "~size", "~sub\\content"]);
        assert_eq!(all.0, ["+extra\\deep\\one 1", "+extra\\two 1", "-gone 1", "~size", "~sub\\content"]);
    }
}
