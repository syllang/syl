//! SMTBMC records unobserved initial memory words as '?' in the Yosys
//! witness and 'x' at tick zero in its VCD. Only the intersection of that
//! VCD sample and the SMT model's uninitialized word ranges can be omitted.
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
};

pub(super) type InitialWords = BTreeMap<Vec<String>, u32>;

#[derive(Default)]
pub(super) struct CoverMemories(BTreeMap<Vec<String>, Memory>);

#[derive(Deserialize)]
struct Memory {
    width: u32,
    size: u32,
    uninitialized: Vec<Range>,
}

#[derive(Deserialize)]
struct Range {
    offset: u64,
    width: u64,
}

impl Memory {
    fn uninitialized(&self, address: u32) -> bool {
        if address >= self.size {
            return false;
        }
        let width = u64::from(self.width);
        let start = u64::from(address) * width;
        let limit = u64::from(self.size) * width;
        self.uninitialized.iter().any(|chunk| {
            chunk.offset <= start
                && chunk
                    .offset
                    .checked_add(chunk.width)
                    .is_some_and(|end| start + width <= end && end <= limit)
        })
    }
}

impl CoverMemories {
    pub fn observe(&mut self, declaration: &str) -> io::Result<()> {
        #[derive(Deserialize)]
        #[serde(tag = "type")]
        enum Declaration {
            #[serde(rename = "mem")]
            Memory {
                path: Vec<String>,
                #[serde(flatten)]
                memory: Memory,
            },
            #[serde(other)]
            Other,
        }

        if let Declaration::Memory { path, memory } = serde_json::from_str(declaration)?
            && self.0.insert(path, memory).is_some()
        {
            return Err(io::Error::other("duplicate SMT memory declaration"));
        }
        Ok(())
    }

    // SMTBMC uses hex suffixes in the VCD and decimal path components
    // in the Yosys witness. Check scope, array bounds and width as well.
    fn word(&self, scope: &[String], name: &str, width: &str) -> Option<(Vec<String>, u32)> {
        let (root, scope) = scope.split_first()?;
        if root != "\\SylFormalHarness" {
            return None;
        }
        let (base, address) = name.strip_suffix('>')?.rsplit_once('<')?;
        let address = u32::from_str_radix(address, 16).ok()?;
        let mut path = scope.to_vec();
        path.push(format!("\\{base}"));
        let memory = self.0.get(&path)?;
        if width.parse::<u32>().ok()? != memory.width || !memory.uninitialized(address) {
            return None;
        }
        path.push(format!("\\[{address}]"));
        Some((path, memory.width))
    }

    // Read only the header and first sample of the solver's own trace.
    // Missing or unsupported records grant no permission to omit a bit.
    pub fn initial_words(&self, vcd: &Path) -> io::Result<InitialWords> {
        let mut words = InitialWords::new();
        if self.0.is_empty() {
            return Ok(words);
        }
        let mut scope = Vec::new();
        let mut ids = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut initial = false;
        for line in BufReader::new(File::open(vcd)?).lines() {
            let line = line?;
            let fields = line.split_whitespace().collect::<Vec<_>>();
            match fields.as_slice() {
                ["$scope", "module", name, "$end"] if !initial => scope.push(format!("\\{name}")),
                ["$upscope", "$end"] if !initial => {
                    scope.pop();
                }
                ["$var", "wire", width, id, name, "$end"] if !initial => {
                    if let Some(word) = self.word(&scope, name, width)
                        && ids.insert((*id).to_owned(), word).is_some()
                    {
                        return Err(io::Error::other("duplicate SMTBMC memory identifier"));
                    }
                }
                ["#0"] if !initial => initial = true,
                [time] if time.starts_with('#') => break,
                [value, id] if initial => {
                    let Some((path, width)) = ids.get(*id) else {
                        continue;
                    };
                    if !seen.insert(path.clone()) {
                        return Err(io::Error::other("duplicate SMTBMC initial memory value"));
                    }
                    if let Some(bits) = value.strip_prefix('b')
                        && bits.len() == *width as usize
                        && bits.bytes().all(|bit| bit == b'x')
                    {
                        words.insert(path.clone(), *width);
                    }
                }
                _ => {}
            }
        }
        Ok(words)
    }
}
