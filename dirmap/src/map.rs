//! Lays out the treemap and draws it with text.
//!
//! A character cell is about twice as tall as it is wide, so each cell holds
//! two square "pixels", one above the other, drawn with a half block.

use dirscan::{human_size, Tree};
use std::io::{self, Write};

struct Kind {
    name: &'static str,
    letter: char,
    color: u32,
    extensions: &'static [&'static str],
}

const OTHER: u8 = 8;
const KINDS: [Kind; 9] = [
    Kind { name: "Programs", letter: 'P', color: 0x338ced, extensions: &[
        "exe", "dll", "sys", "msi", "msix", "appx", "msp", "ocx", "lib", "a", "so", "pdb", "rlib", "rmeta", "o", "obj",
        "node", "pyd", "jar", "mui", "efi", "cat"] },
    Kind { name: "Archives", letter: 'Z', color: 0xe76624, extensions: &[
        "zip", "7z", "rar", "gz", "tar", "xz", "bz2", "zst", "tgz", "cab", "iso", "whl", "vhd", "vhdx", "vmdk", "wim",
        "esd", "img", "nupkg"] },
    Kind { name: "Images", letter: 'I', color: 0x00a888, extensions: &[
        "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "psd", "svg", "ico", "raw", "cr2", "nef",
        "dng", "blp", "dds", "tga", "exr"] },
    Kind { name: "Audio", letter: 'A', color: 0xd28e05, extensions: &[
        "mp3", "wav", "flac", "ogg", "m4a", "aac", "wma", "opus", "aif", "aiff", "mid"] },
    Kind { name: "Video", letter: 'V', color: 0xe24d8b, extensions: &[
        "mp4", "mkv", "avi", "mov", "wmv", "webm", "m4v", "mpg", "mpeg", "flv", "m2ts", "bk2"] },
    Kind { name: "Documents", letter: 'D', color: 0x0aac23, extensions: &[
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "odt", "epub", "csv", "md", "log", "one",
        "pst", "ost"] },
    Kind { name: "Code", letter: 'C', color: 0x9887ef, extensions: &[
        "rs", "py", "pyc", "js", "mjs", "ts", "tsx", "jsx", "map", "c", "cc", "cpp", "h", "hpp", "cs", "java", "go",
        "lua", "html", "htm", "css", "json", "xml", "yml", "yaml", "toml", "sql", "ps1", "sh", "bat"] },
    Kind { name: "Data", letter: 'B', color: 0xeb6263, extensions: &[
        "db", "sqlite", "sqlite3", "mdf", "ldf", "edb", "pak", "ucas", "utoc", "vpk", "bsa", "ba2", "assets", "bundle",
        "idx", "pack", "safetensors", "gguf", "ckpt", "pt", "pth", "onnx", "bin", "dat", "data", "parquet", "npy"] },
    Kind { name: "Other", letter: '.', color: 0x7c7c7c, extensions: &[] },
];
/// Title bar shades for the first level and the ones below it.
const TITLE_COLORS: [u32; 2] = [0x3a3a3a, 0x262626];
const TITLE_TEXT: u32 = 0xf4f4f4;

fn kind_of(name: &str) -> u8 {
    let Some((_, extension)) = name.rsplit_once('.') else { return OTHER };
    KINDS
        .iter()
        .position(|k| k.extensions.iter().any(|e| e.eq_ignore_ascii_case(extension)))
        .map_or(OTHER, |i| i as u8)
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// A rectangle of whole cells or pixels: left, top, right, bottom.
type Grid = [usize; 4];

impl Rect {
    fn new([left, top, right, bottom]: Grid) -> Rect {
        Rect { x: left as f64, y: top as f64, w: (right - left) as f64, h: (bottom - top) as f64 }
    }

    /// Rounds the edges, so rectangles that share an edge still do.
    fn round(self, sx: f64, sy: f64) -> Grid {
        [self.x * sx, self.y * sy, (self.x + self.w) * sx, (self.y + self.h) * sy]
            .map(|v| v.round() as usize)
    }
}

/// Splits `area` between `items` (largest first) in proportion to their sizes,
/// keeping the pieces close to square. Items too small to see are left out;
/// the space they would share is returned.
fn squarify(items: &[(u32, u64)], area: Rect, mut place: impl FnMut(u32, Rect)) -> Rect {
    let total: f64 = items.iter().map(|i| i.1 as f64).sum();
    let mut rest = area;
    if total <= 0.0 {
        return rest;
    }
    let scale = area.w * area.h / total;
    let mut start = 0;
    while start < items.len() && items[start].1 > 0 && rest.w * rest.h > 0.25 {
        let side = rest.w.min(rest.h);
        let first = items[start].1 as f64 * scale;
        let (mut sum, mut worst, mut end) = (0.0, f64::INFINITY, start);
        // Grow the row for as long as its worst width-to-height ratio improves.
        while end < items.len() && items[end].1 > 0 {
            let last = items[end].1 as f64 * scale;
            let new_sum: f64 = sum + last;
            let thickness = new_sum / side;
            let ratio = (first / thickness / thickness).max(thickness * thickness / last);
            if ratio > worst {
                break;
            }
            (sum, worst, end) = (new_sum, ratio, end + 1);
        }

        let across = rest.w >= rest.h;
        let thickness = (sum / side).min(rest.w.max(rest.h));
        let mut offset = 0.0;
        for &(id, size) in &items[start..end] {
            let length = size as f64 * scale / sum * side;
            place(id, if across {
                Rect { x: rest.x, y: rest.y + offset, w: thickness, h: length }
            } else {
                Rect { x: rest.x + offset, y: rest.y, w: length, h: thickness }
            });
            offset += length;
        }
        if across {
            rest.x += thickness;
            rest.w -= thickness;
        } else {
            rest.y += thickness;
            rest.h -= thickness;
        }
        start = end;
    }
    rest
}

#[derive(Clone, Copy)]
struct Pixel {
    color: u32,
    kind: Option<u8>,
}

pub struct Map<'a> {
    tree: &'a Tree,
    width: usize,
    height: usize,
    depth: usize,
    pixels: Vec<Pixel>,
    /// Title characters and their background, drawn instead of the pixels.
    text: Vec<Option<(char, u32)>>,
}

impl<'a> Map<'a> {
    pub fn new(tree: &'a Tree, width: usize, height: usize, depth: usize) -> Self {
        let mut map = Map {
            tree,
            width,
            height,
            depth,
            pixels: vec![Pixel { color: 0, kind: None }; width * height * 2],
            text: vec![None; width * height],
        };
        map.split(0, [0, 0, width, height], 0);
        map
    }

    fn sizes(&self, folder: u32) -> Vec<(u32, u64)> {
        let children = self.tree.children(folder).iter();
        children.map(|&c| (c, self.tree.nodes[c as usize].size)).collect()
    }

    /// Divides an area of cells between the entries of a folder.
    fn split(&mut self, folder: u32, [left, top, right, bottom]: Grid, level: usize) {
        let mut placed = Vec::new();
        let area = Rect::new([left, top * 2, right, bottom * 2]);
        let rest = squarify(&self.sizes(folder), area, |id, r| placed.push((id, r)));
        self.paint(rest.round(1.0, 1.0), OTHER);
        for (id, r) in placed {
            self.tile(id, r.round(1.0, 0.5), level);
        }
    }

    /// Draws one file or folder, with a title if there is room for it.
    fn tile(&mut self, id: u32, area: Grid, level: usize) {
        let [left, mut top, mut right, bottom] = area;
        let (w, h) = (right.saturating_sub(left), bottom.saturating_sub(top));
        if w == 0 || h == 0 {
            return;
        }
        let is_dir = self.tree.nodes[id as usize].is_dir;
        let titled = level < self.depth && w >= 8 && h >= 2;
        // An empty column keeps the top-level tiles apart.
        if level == 0 && w >= 4 {
            right -= 1;
        }
        if titled {
            self.title(id, [left, top, right, bottom], level);
            top += 1;
        }
        if titled && is_dir && level + 1 < self.depth && h >= 5 {
            self.split(id, [left, top, right, bottom], level + 1);
        } else {
            self.fill(id, [left, top * 2, right, bottom * 2]);
        }
    }

    fn title(&mut self, id: u32, [left, top, right, _]: Grid, level: usize) {
        let node = &self.tree.nodes[id as usize];
        // The last column stays blank so that neighboring titles do not touch.
        let width = right - left - 1;
        let size = human_size(node.size);
        // Wide characters would push the rest of the row out of line.
        let narrow = |c: char| if c.is_control() || c >= '\u{1100}' { '?' } else { c };
        let mut name: Vec<char> = node.name.chars().map(narrow).collect();
        if node.is_dir {
            name.push('\\');
        }
        // Show the size only if a readable part of the name still fits.
        let with_size = width >= size.len() + 2 + name.len().min(8);
        let room = if with_size { width - size.len() - 2 } else { width };
        if name.len() > room {
            name.truncate(room.saturating_sub(1));
            name.push('~');
        }
        let mut line = name;
        if with_size {
            line.resize(width - size.len(), ' ');
            line.extend(size.chars());
        }
        line.resize(width + 1, ' ');
        let background = TITLE_COLORS[level.min(1)];
        for (cell, c) in self.text[top * self.width + left..].iter_mut().zip(line) {
            *cell = Some((c, background));
        }
    }

    /// Fills an area of pixels with all files below `id`, colored by type.
    /// Uses an explicit stack, so deep folders cannot overflow the call stack.
    fn fill(&mut self, id: u32, area: Grid) {
        let mut pending = vec![(id, Rect::new(area))];
        while let Some((id, area)) = pending.pop() {
            let node = &self.tree.nodes[id as usize];
            let [left, top, right, bottom] = area.round(1.0, 1.0);
            if left == right || top == bottom {
                continue;
            }
            if !node.is_dir {
                self.paint([left, top, right, bottom], kind_of(&node.name));
            } else if (right - left) * (bottom - top) == 1 {
                // Too small to divide: show the largest file inside.
                let mut largest = id;
                while let Some(&child) = self.tree.children(largest).first() {
                    largest = child;
                }
                self.paint([left, top, right, bottom], kind_of(&self.tree.nodes[largest as usize].name));
            } else {
                let rest = squarify(&self.sizes(id), area, |id, r| pending.push((id, r)));
                self.paint(rest.round(1.0, 1.0), OTHER);
            }
        }
    }

    /// Darkens the right and bottom edge so that neighbors stay distinct.
    fn paint(&mut self, [left, top, right, bottom]: Grid, kind: u8) {
        let color = KINDS[kind as usize].color;
        let bottom = bottom.min(self.height * 2);
        let right = right.min(self.width);
        for y in top..bottom {
            for x in left..right {
                let edge = (right - left > 2 && x == right - 1) || (bottom - top > 2 && y == bottom - 1);
                self.pixels[y * self.width + x] =
                    Pixel { color: if edge { darken(color) } else { color }, kind: Some(kind) };
            }
        }
    }

    pub fn write(&self, out: &mut impl Write, color: bool) -> io::Result<()> {
        for row in 0..self.height {
            let mut colors = (None, None);
            let mut line = String::new();
            for column in 0..self.width {
                let upper = self.pixels[row * 2 * self.width + column];
                let lower = self.pixels[(row * 2 + 1) * self.width + column];
                let title = self.text[row * self.width + column];
                if !color {
                    line.push(match (title, upper.kind.or(lower.kind)) {
                        (Some((c, _)), _) => c,
                        (None, Some(kind)) => KINDS[kind as usize].letter,
                        (None, None) => ' ',
                    });
                    continue;
                }
                let (c, front, back) = match title {
                    Some((c, background)) => (c, Some(TITLE_TEXT), Some(background)),
                    None => match (upper.kind, lower.kind) {
                        (None, None) => (' ', None, None),
                        (None, Some(_)) => ('▄', Some(lower.color), None),
                        (Some(_), None) => ('▀', Some(upper.color), None),
                        _ => ('▀', Some(upper.color), Some(lower.color)),
                    },
                };
                if colors != (front, back) {
                    line.push_str("\x1b[0m");
                    if let Some(front) = front {
                        line.push_str(&sgr(38, front));
                    }
                    if let Some(back) = back {
                        line.push_str(&sgr(48, back));
                    }
                    colors = (front, back);
                }
                line.push(c);
            }
            let end = if color { "\x1b[0m" } else { "" };
            writeln!(out, "{}{end}", line.trim_end())?;
        }
        Ok(())
    }
}

fn darken(color: u32) -> u32 {
    let part = |shift: u32| (((color >> shift) & 0xff) * 7 / 10) << shift;
    part(16) | part(8) | part(0)
}

fn sgr(target: u8, color: u32) -> String {
    format!("\x1b[{target};2;{};{};{}m", color >> 16, (color >> 8) & 0xff, color & 0xff)
}

/// Lists the file types by size, wrapped to `width` columns.
pub fn write_legend(out: &mut impl Write, tree: &Tree, width: usize, color: bool) -> io::Result<()> {
    let mut totals = [0u64; KINDS.len()];
    for node in tree.nodes.iter().filter(|n| !n.is_dir) {
        totals[kind_of(&node.name) as usize] += node.size;
    }
    let mut kinds: Vec<_> = KINDS.iter().zip(totals).filter(|k| k.1 > 0).collect();
    kinds.sort_by_key(|k| std::cmp::Reverse(k.1));

    let mut used = 0;
    for (kind, size) in kinds {
        let label = format!("{} {}", kind.name, human_size(size));
        let length = label.len() + 3;
        if used > 0 && used + 2 + length > width {
            writeln!(out)?;
            used = 0;
        }
        if used > 0 {
            write!(out, "  ")?;
            used += 2;
        }
        if color {
            write!(out, "{}██\x1b[0m {label}", sgr(38, kind.color))?;
        } else {
            write!(out, "{}= {label}", kind.letter)?;
        }
        used += length;
    }
    if used > 0 {
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_file_types() {
        assert_eq!(KINDS[kind_of("Movie.MP4") as usize].name, "Video");
        assert_eq!(kind_of("README"), OTHER);
        assert_eq!(kind_of("x.unknown"), OTHER);
    }

    #[test]
    fn areas_match_sizes_and_stay_inside() {
        let items = [(1, 600), (2, 300), (3, 80), (4, 20), (5, 0)];
        let area = Rect { x: 3.0, y: 5.0, w: 50.0, h: 20.0 };
        let mut placed = Vec::new();
        squarify(&items, area, |id, r| placed.push((id, r)));
        assert_eq!(placed.len(), 4);
        for (id, r) in placed {
            let size = items[id as usize - 1].1 as f64;
            assert!((r.w * r.h - size).abs() < 1e-6, "{id}: {r:?}");
            assert!(r.x >= 3.0 && r.y >= 5.0);
            assert!(r.x + r.w <= 53.0 + 1e-9 && r.y + r.h <= 25.0 + 1e-9);
        }
    }
}
