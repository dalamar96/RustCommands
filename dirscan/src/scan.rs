//! Reads a whole folder tree into memory, using all CPU cores.

use crate::listing::{self, Listing};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::thread;

pub struct Node {
    pub name: Box<str>,
    pub size: u64,
    pub is_dir: bool,
    /// Same for all hard links to one file; None if unknown.
    file_id: Option<u64>,
    parent: u32,
    /// Range of this folder's entries in `Tree::nodes` and `Tree::order`.
    children: Range<u32>,
}

pub struct Tree {
    /// The root is first, and every node comes after its parent.
    pub nodes: Vec<Node>,
    /// Node numbers; each folder's `children` range is sorted largest first.
    order: Vec<u32>,
    /// Entries that could not be read.
    pub skipped: u64,
}

impl Tree {
    /// Entries of a folder, largest first.
    pub fn children(&self, node: u32) -> &[u32] {
        let range = &self.nodes[node as usize].children;
        &self.order[range.start as usize..range.end as usize]
    }
}

struct Shared {
    nodes: Vec<Node>,
    pending: Vec<(u32, PathBuf)>,
    /// Workers currently reading a folder, which may still add to `pending`.
    busy: usize,
    skipped: u64,
}

pub fn scan(root: &Path) -> io::Result<Tree> {
    // Reports an unreadable root as an error. File IDs are only unique within
    // one drive, which is enough because links to other drives are not followed.
    let hard_links = listing::supports_hard_links(root)?;
    let shared = Mutex::new(Shared {
        nodes: vec![Node {
            name: "".into(),
            size: 0,
            is_dir: true,
            file_id: None,
            parent: 0,
            children: 0..0,
        }],
        pending: vec![(0, root.to_path_buf())],
        busy: 0,
        skipped: 0,
    });
    let changed = Condvar::new();
    let threads = thread::available_parallelism().map_or(4, |n| n.get());
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| worker(&shared, &changed));
        }
    });

    let Shared { mut nodes, skipped, .. } = shared.into_inner().unwrap();
    if hard_links {
        count_hard_links_once(&mut nodes);
    }
    // Children come after their parent, so going backwards completes each
    // folder's size before it is added to its own parent.
    for i in (1..nodes.len()).rev() {
        let (parent, size) = (nodes[i].parent as usize, nodes[i].size);
        nodes[parent].size += size;
    }
    let mut order: Vec<u32> = (0..nodes.len() as u32).collect();
    for node in &nodes {
        order[node.children.start as usize..node.children.end as usize]
            .sort_unstable_by_key(|&c| (std::cmp::Reverse(nodes[c as usize].size), c));
    }
    Ok(Tree { nodes, order, skipped })
}

/// A file with several hard links is one file with several names. Counts it
/// only under the name that sorts first, and as 0 bytes under the others.
fn count_hard_links_once(nodes: &mut [Node]) {
    let mut files: Vec<(u64, u32)> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| !n.is_dir)
        .filter_map(|(i, n)| Some((n.file_id?, i as u32)))
        .collect();
    files.sort_unstable();

    for links in files.chunk_by(|a, b| a.0 == b.0).filter(|links| links.len() > 1) {
        // Node numbers depend on thread timing, so compare paths instead to
        // get the same result every time.
        let keep = links.iter().map(|l| l.1).min_by_key(|&i| path_of(nodes, i)).unwrap();
        // Folder listings can hold an outdated size for links that were not
        // the one used to change the file; the largest is the best guess.
        let size = links.iter().map(|l| nodes[l.1 as usize].size).max().unwrap();
        for &(_, i) in links {
            nodes[i as usize].size = if i == keep { size } else { 0 };
        }
    }
}

/// Names from just below the root down to `node`.
fn path_of(nodes: &[Node], mut node: u32) -> Vec<&str> {
    let mut path = Vec::new();
    while node != 0 {
        path.push(&*nodes[node as usize].name);
        node = nodes[node as usize].parent;
    }
    path.reverse();
    path
}

/// Reads folders until none are left and no other worker can add more.
fn worker(shared: &Mutex<Shared>, changed: &Condvar) {
    let mut found = Vec::new();
    let mut buffer = listing::buffer();
    loop {
        let (id, dir) = {
            let idle = |s: &mut Shared| s.pending.is_empty() && s.busy > 0;
            let mut s = changed.wait_while(shared.lock().unwrap(), idle).unwrap();
            let Some(next) = s.pending.pop() else { return };
            s.busy += 1;
            next
        };

        let mut skipped = 0;
        match listing::read(&dir, &mut buffer) {
            Ok(Listing { entries, unreadable }) => {
                skipped += unreadable;
                for entry in entries {
                    let path = entry.is_dir.then(|| dir.join(&entry.name));
                    let node = Node {
                        name: entry.name.to_string_lossy().into(),
                        size: entry.size,
                        is_dir: entry.is_dir,
                        file_id: entry.file_id,
                        parent: id,
                        children: 0..0,
                    };
                    found.push((node, path));
                }
            }
            Err(_) => skipped += 1,
        }

        let mut s = shared.lock().unwrap();
        s.busy -= 1;
        s.skipped += skipped;
        let first = s.nodes.len() as u32;
        for (node, subfolder) in found.drain(..) {
            if let Some(path) = subfolder {
                let id = s.nodes.len() as u32;
                s.pending.push((id, path));
            }
            s.nodes.push(node);
        }
        s.nodes[id as usize].children = first..s.nodes.len() as u32;
        // Wake the others if there is work to share, or if everything is done.
        if s.pending.len() > 1 || s.busy == 0 {
            changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn sparse_files_count_only_what_is_on_disk() {
        let root = std::env::temp_dir().join(format!("dir-sparse-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("disk.img");
        fs::write(&path, [1; 10]).unwrap();
        let marked = std::process::Command::new("fsutil").args(["sparse", "setflag"]).arg(&path).output();
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(100 << 20).unwrap();
        drop(file);
        let tree = scan(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert!(marked.unwrap().status.success());
        assert!(tree.nodes[0].size < 1 << 20, "{}", tree.nodes[0].size);
    }

    #[test]
    fn hard_links_count_once_under_the_first_name() {
        let root = std::env::temp_dir().join(format!("dir-links-{}", std::process::id()));
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        fs::write(root.join("b/original"), [0; 1000]).unwrap();
        fs::write(root.join("b/same size, other file"), [0; 1000]).unwrap();
        fs::hard_link(root.join("b/original"), root.join("a/link")).unwrap();
        fs::hard_link(root.join("b/original"), root.join("b/link")).unwrap();
        let tree = scan(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();

        let sizes: Vec<_> = tree.children(0).iter().map(|&c| &tree.nodes[c as usize]).collect();
        assert_eq!(tree.nodes[0].size, 2000);
        assert!(sizes.iter().all(|n| n.size == 1000));
    }

    #[test]
    fn reads_folders_larger_than_the_buffer() {
        let root = std::env::temp_dir().join(format!("dir-many-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        for i in 0..1500 {
            fs::write(root.join(format!("{i:0>60}-\u{e9}\u{4e2d}")), [0; 3]).unwrap();
        }
        let tree = scan(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert_eq!((tree.children(0).len(), tree.nodes[0].size), (1500, 4500));
        assert!(tree.nodes[1..].iter().all(|n| n.name.ends_with("-\u{e9}\u{4e2d}")));
    }

    #[test]
    fn sums_nested_folders_largest_first() {
        let root = std::env::temp_dir().join(format!("dir-test-{}", std::process::id()));
        fs::create_dir_all(root.join("sub/deep")).unwrap();
        fs::write(root.join("small.txt"), [0; 10]).unwrap();
        fs::write(root.join("sub/a"), [0; 100]).unwrap();
        fs::write(root.join("sub/deep/b"), [0; 200]).unwrap();
        let tree = scan(&root).unwrap();
        fs::remove_dir_all(&root).unwrap();

        let list = |id: u32| -> Vec<(&str, u64)> {
            let nodes = tree.children(id).iter().map(|&c| &tree.nodes[c as usize]);
            nodes.map(|n| (&*n.name, n.size)).collect()
        };
        assert_eq!(tree.nodes[0].size, 310);
        assert_eq!(list(0), [("sub", 300), ("small.txt", 10)]);
        assert_eq!(list(tree.children(0)[0]), [("deep", 200), ("a", 100)]);
    }
}
