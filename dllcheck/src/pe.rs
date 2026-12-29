//! Reads the parts of .exe and .dll files that matter for loading DLLs.
//! Every read is checked, so damaged files cause errors rather than crashes.

use std::collections::HashSet;
use std::path::Path;

pub const X86: u16 = 0x014c;
/// Longest list accepted, to stop at some point in damaged files.
const LIMIT: usize = 100_000;

pub fn machine_name(machine: u16) -> String {
    match machine {
        X86 => "32-bit".into(),
        0x8664 => "64-bit".into(),
        0xaa64 => "64-bit ARM".into(),
        other => format!("unknown processor type 0x{other:04x}"),
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Function {
    Name(String),
    Number(u32),
}

pub struct Import {
    pub dll: String,
    pub functions: Vec<Function>,
    /// Loaded only when first used, so the program starts without it.
    pub delayed: bool,
}

pub struct Image {
    pub machine: u16,
    pub dotnet: bool,
    pub imports: Vec<Import>,
    exports: HashSet<Function>,
}

struct Reader {
    data: Vec<u8>,
    /// Address in memory, size and position in the file of each section.
    sections: Vec<(usize, usize, usize)>,
    wide: bool,
}

impl Reader {
    fn bytes<const N: usize>(&self, offset: usize) -> Option<[u8; N]> {
        self.data.get(offset..offset.checked_add(N)?)?.try_into().ok()
    }

    fn u16(&self, offset: usize) -> Option<usize> {
        self.bytes(offset).map(|b| u16::from_le_bytes(b) as usize)
    }

    fn u32(&self, offset: usize) -> Option<usize> {
        self.bytes(offset).map(|b| u32::from_le_bytes(b) as usize)
    }

    /// Position in the file of an address in memory.
    fn at(&self, address: usize) -> Option<usize> {
        let section = self.sections.iter().find(|s| address >= s.0 && address - s.0 < s.1);
        section.map(|s| address - s.0 + s.2)
    }

    fn text(&self, address: usize) -> Option<String> {
        let rest = self.data.get(self.at(address)?..)?;
        let end = rest.iter().take(4096).position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&rest[..end]).into_owned())
    }

    /// Functions in a zero-terminated import table.
    fn functions(&self, address: usize) -> Option<Vec<Function>> {
        let start = self.at(address)?;
        let size = if self.wide { 8 } else { 4 };
        let mut functions = Vec::new();
        for i in 0..LIMIT {
            let offset = start + i * size;
            let low = self.u32(offset)?;
            let high = if self.wide { self.u32(offset + 4)? } else { low };
            if low == 0 && high == 0 {
                break;
            }
            functions.push(if high & 0x8000_0000 != 0 {
                Function::Number((low & 0xffff) as u32)
            } else {
                Function::Name(self.text(low + 2)?) // after a 2-byte search hint
            });
        }
        Some(functions)
    }

    fn imports(&self, address: usize, delayed: bool) -> Option<Vec<Import>> {
        let mut imports = Vec::new();
        if address == 0 {
            return Some(imports);
        }
        let start = self.at(address)?;
        for i in 0..LIMIT {
            let (name, table) = if delayed {
                let entry = start + i * 32;
                let name = self.u32(entry + 4)?;
                // Very old files use another address format; skip those.
                if name != 0 && self.u32(entry)? & 1 == 0 {
                    continue;
                }
                (name, self.u32(entry + 16)?)
            } else {
                let entry = start + i * 20;
                let table = self.u32(entry)?;
                (self.u32(entry + 12)?, if table != 0 { table } else { self.u32(entry + 16)? })
            };
            if name == 0 {
                break;
            }
            imports.push(Import { dll: self.text(name)?, functions: self.functions(table)?, delayed });
        }
        Some(imports)
    }

    fn exports(&self, address: usize) -> Option<HashSet<Function>> {
        let mut exports = HashSet::new();
        if address == 0 {
            return Some(exports);
        }
        let table = self.at(address)?;
        let base = self.u32(table + 16)?;
        let functions = self.u32(table + 20)?.min(LIMIT);
        let addresses = if functions > 0 { self.at(self.u32(table + 28)?)? } else { 0 };
        for i in 0..functions {
            if self.u32(addresses + i * 4)? != 0 {
                exports.insert(Function::Number((base + i) as u32));
            }
        }
        let names = self.u32(table + 24)?.min(LIMIT);
        let list = if names > 0 { self.at(self.u32(table + 32)?)? } else { 0 };
        for i in 0..names {
            exports.insert(Function::Name(self.text(self.u32(list + i * 4)?)?));
        }
        Some(exports)
    }
}

impl Image {
    pub fn open(path: &Path) -> Result<Image, String> {
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        if !data.starts_with(b"MZ") {
            return Err("not a Windows program or DLL".into());
        }
        Self::parse(data).ok_or_else(|| "the file is damaged or of an unknown kind".into())
    }

    fn parse(data: Vec<u8>) -> Option<Image> {
        let mut reader = Reader { data, sections: Vec::new(), wide: false };
        let header = reader.u32(0x3c)?;
        if reader.bytes(header)? != *b"PE\0\0" {
            return None;
        }
        let machine = reader.u16(header + 4)? as u16;
        let section_count = reader.u16(header + 6)?;
        let optional = header + 24;
        reader.wide = reader.u16(optional)? == 0x20b;
        let sections = optional + reader.u16(header + 20)?;
        for i in 0..section_count {
            let section = sections + i * 40;
            let size = reader.u32(section + 16)?;
            reader.sections.push((reader.u32(section + 12)?, size, reader.u32(section + 20)?));
        }

        let directories = optional + if reader.wide { 112 } else { 96 };
        let count = reader.u32(directories - 4)?;
        let directory = |i: usize| if i < count { reader.u32(directories + i * 8) } else { Some(0) };
        let mut imports = reader.imports(directory(1)?, false)?;
        imports.extend(reader.imports(directory(13)?, true)?);
        let exports = reader.exports(directory(0)?)?;
        Some(Image { machine, dotnet: directory(14)? != 0, imports, exports })
    }

    /// Which of `functions` this DLL does not offer.
    pub fn lacks(&self, functions: &[Function]) -> Vec<String> {
        let missing = functions.iter().filter(|f| !self.exports.contains(f));
        missing
            .map(|f| match f {
                Function::Name(name) => name.clone(),
                Function::Number(number) => format!("function number {number}"),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_files_do_not_crash() {
        let data = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(Image::parse(data.clone()).is_some());
        for length in (0..2000).step_by(7) {
            assert!(Image::parse(data[..length].to_vec()).is_none());
        }
        for i in (0x3c..1500).step_by(3) {
            let mut damaged = data[..data.len().min(200_000)].to_vec();
            damaged[i] ^= 0xff;
            let _ = Image::parse(damaged);
        }
    }
}
