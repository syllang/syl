//! Version 1 of the JSON interface shared by emit, trace and editor clients.
//! All spans are half-open and positions use zero-based UTF-16 line coordinates.

use serde::{Deserialize, Serialize};
use syl_session::{hardware::Bindings, instance::InstanceMode};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RtlMap {
    pub kind: String,
    pub schema_version: u32,
    /// Actual emitted module name, independent of the spelling of --top.
    pub top: Option<String>,
    /// Older v1 maps predate parameter binding and always describe templates.
    #[serde(default = "crate::rtl::template")]
    pub mode: InstanceMode,
    #[serde(default, with = "syl_session::instance::parameters")]
    pub parameters: Bindings,
    pub source_comments: bool,
    pub layout: Layout,
    /// Absolute --out or --out-dir destination, absent for stdout.
    pub output: Option<String>,
    pub sources: Vec<SourceFile>,
    pub modules: Vec<Module>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Combined,
    Split,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceFile {
    pub uri: String,
    pub sha256: String,
    /// A bundled standard library module, independent of its extraction path.
    /// User files and overlays never include their text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded_text: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub canonical_path: Vec<String>,
    pub file: Option<String>,
    pub uri: Option<String>,
    pub sha256: String,
    pub symbols: Vec<Symbol>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Symbol {
    pub kind: String,
    pub name: String,
    pub scope: Vec<String>,
    pub source_name: Option<String>,
    pub source: Option<Location>,
    pub generated: Location,
    pub expansion_stack: Vec<Expansion>,
    pub width: Option<String>,
    /// Effective packed width for a port of the concrete root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_width: Option<u64>,
    pub depth: Option<String>,
    pub direction: Option<String>,
    pub target: Option<String>,
    pub target_canonical_path: Vec<String>,
    pub external: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Expansion {
    pub callable: String,
    pub instance: String,
    pub source_name: Option<String>,
    pub source: Option<Location>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Location {
    /// Absent for a generated identifier on stdout.
    pub uri: Option<String>,
    pub start_byte: usize,
    pub end_byte: usize,
    pub range: Range,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}
