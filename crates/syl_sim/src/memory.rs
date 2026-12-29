//! Sparse, transactional readmemh loading. Addresses and data are hexadecimal.
use crate::{SimDesign, SimError, SimLoadError, SimMem, Value};
use std::{collections::BTreeMap, sync::Arc};

impl SimDesign {
    pub(crate) fn initialize_images(
        mut self,
        mut load: impl FnMut(&str) -> Result<Arc<str>, String>,
    ) -> Result<Self, SimLoadError> {
        for mem in &mut self.memories {
            if let Some(path) = &mem.init_file {
                mem.initial =
                    load(path)
                        .and_then(|text| mem.parse_hex(&text))
                        .map_err(|message| SimLoadError::Image {
                            declared: path.clone(),
                            span: mem.source.span(),
                            message,
                        })?;
            }
        }
        Ok(self)
    }

    pub(crate) fn memory_index(&self, path: &str) -> Result<usize, String> {
        let mut ids = self
            .memories
            .iter()
            .enumerate()
            .filter(|(_, m)| m.source.path == path || m.source.name == path);
        let (i, _) = ids.next().ok_or_else(|| format!("unknown memory {path}"))?;
        if ids.next().is_some() {
            return Err(format!("ambiguous memory {path}, use a hierarchical path"));
        }
        Ok(i)
    }

    /// Overlay a readmemh image before compiling or creating any simulation backend.
    pub fn load_memory_hex(&mut self, path: &str, content: &str) -> Result<(), SimError> {
        let i = self.memory_index(path).map_err(SimError::Invalid)?;
        let values = self.memories[i]
            .parse_hex(content)
            .map_err(SimError::Invalid)?;
        self.memories[i].initial.extend(values);
        Ok(())
    }
}

impl SimMem {
    // Accelerated engines lay out each 64-bit limb in its own address bank.
    pub(crate) fn storage_words(&self) -> usize {
        self.depth as usize * self.width.div_ceil(64) as usize
    }

    pub(crate) fn initial_words(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.initial.iter().flat_map(move |(&addr, v)| {
            (0..self.width.div_ceil(64)).map(move |i| {
                let low = i * 64;
                let word = v
                    .slice(low, (self.width - low).min(64))
                    .into_two_state()
                    .as_u64()
                    .expect("one two-state limb");
                (i as usize * self.depth as usize + addr as usize, word)
            })
        })
    }

    pub(crate) fn parse_hex(&self, content: &str) -> Result<BTreeMap<u32, Value>, String> {
        let mut values = BTreeMap::new();
        visit_hex(content, &self.source.path, self.depth, |addr, value| {
            if value.width() > self.width
                && value.slice(self.width, value.width() - self.width).as_u64() != Some(0)
            {
                return Err("word exceeds memory width");
            }
            values.insert(addr, value.resized(self.width));
            Ok(())
        })?;
        Ok(values)
    }

    /// Check readmemh syntax before packaging a template with unknown memory
    /// dimensions. Loading a concrete memory also checks its width and depth.
    pub fn validate_hex_syntax(content: &str) -> Result<(), String> {
        visit_hex(content, "image", u32::MAX, |_, _| Ok(()))
    }
}

fn visit_hex(
    content: &str,
    name: &str,
    depth: u32,
    mut word: impl FnMut(u32, Value) -> Result<(), &'static str>,
) -> Result<(), String> {
    let mut addr = 0;
    let mut block = false;
    for (i, line) in content.lines().enumerate() {
        let error = |s: &str| format!("memory {} line {}: {s}", name, i + 1);
        let mut text = String::new();
        let mut rest = line;
        while !rest.is_empty() {
            if block {
                let Some((_, tail)) = rest.split_once("*/") else {
                    break;
                };
                rest = tail;
                block = false;
            } else if let Some((head, tail)) = rest.split_once("/*")
                && !head.contains("//")
            {
                text.push_str(head);
                text.push(' ');
                block = true;
                rest = tail;
            } else {
                text.push_str(rest.split_once("//").map_or(rest, |(s, _)| s));
                break;
            }
        }
        for token in text.split_whitespace() {
            let token = token.replace('_', "");
            if let Some(s) = token.strip_prefix('@') {
                addr =
                    u32::from_str_radix(s, 16).map_err(|_| error("invalid hexadecimal address"))?;
                if addr >= depth {
                    return Err(error("address outside memory"));
                }
                continue;
            }
            if addr >= depth {
                return Err(error("image exceeds memory depth"));
            }
            let mut bits = String::new();
            for digit in token.chars() {
                match digit {
                    'x' | 'X' => bits.push_str("xxxx"),
                    'z' | 'Z' => bits.push_str("zzzz"),
                    d => bits.push_str(&format!(
                        "{:04b}",
                        d.to_digit(16)
                            .ok_or_else(|| error("invalid hexadecimal digit"))?
                    )),
                }
            }
            let value = bits.parse::<Value>().map_err(|s| error(&s))?;
            word(addr, value).map_err(error)?;
            addr += 1;
        }
    }
    if block {
        return Err("unterminated block comment in hex image".into());
    }
    Ok(())
}
