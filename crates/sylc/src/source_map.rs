//! Cross-probe the exact output text against the analyzed Syl source files.

mod schema;
pub use schema::{
    Expansion, Layout, Location, Module, Position, Range, RtlMap, SourceFile, Symbol,
};

use crate::{cli_error, rtl::Target};
use sha2::{Digest, Sha256};
use std::path::Path;
use syl_emit::{
    EmitOptions, EmittedSvBundle, EmittedSvSource, SourceLocation, SourceLocationLookup,
    SvModuleMap, SvSymbol,
};
use syl_session::{
    AnalysisSnapshot,
    instance::{self, InstanceMode},
};
use syl_span::{Diagnostic, SourceFile as Text, SourceId, SourceMap, SourcePosition, Span};
use url::Url;

pub(crate) const KIND: &str = "syl.sourceMap";
pub(crate) const VERSION: u32 = 1;

pub(crate) struct SourceLookup<'a>(pub(crate) &'a SourceMap);

impl SourceLocationLookup for SourceLookup<'_> {
    fn lookup(&self, index: usize, offset: usize) -> Option<SourceLocation> {
        let id = SourceId::new(index);
        let file = self.0.file(id)?;
        let position = file.utf16_range(Span::new_in(id, offset, offset))?.start;
        Some(SourceLocation::new(file.artifact_uri(), position.line + 1))
    }
}

pub(crate) enum Artifact<'a> {
    Combined(&'a EmittedSvSource),
    Split(&'a EmittedSvBundle),
}

impl Artifact<'_> {
    pub(crate) fn json(
        &self,
        sources: &SourceMap,
        output: Option<&Path>,
        target: &Target,
        comments: bool,
    ) -> Result<String, Box<Diagnostic>> {
        let output = output
            .map(std::path::absolute)
            .transpose()
            .map_err(|e| cli_error("E_IO", e.to_string()))?;
        let map = self
            .build(sources, output.as_deref(), target, comments)
            .map_err(|e| cli_error("E_EMIT", e))?;
        let mut json =
            serde_json::to_string_pretty(&map).map_err(|e| cli_error("E_EMIT", e.to_string()))?;
        json.push('\n');
        Ok(json)
    }

    fn build(
        &self,
        sources: &SourceMap,
        output: Option<&Path>,
        target: &Target,
        comments: bool,
    ) -> Result<RtlMap, String> {
        let mut modules = vec![];
        let layout = match self {
            Self::Combined(source) => {
                let generated = GeneratedFile::new(output, source.content())?;
                for module in source.modules() {
                    modules.push(generated.module(sources, module));
                }
                Layout::Combined
            }
            Self::Split(bundle) => {
                let dir = output.ok_or("missing source map output directory")?;
                for file in bundle.files() {
                    let path = dir.join(file.file_name());
                    let generated = GeneratedFile::new(Some(&path), file.content())?;
                    modules.push(generated.module(sources, file.module_map()));
                }
                Layout::Split
            }
        };
        if let Some(root) = modules.last_mut() {
            for symbol in &mut root.symbols {
                if symbol.kind == "port" {
                    symbol.effective_width = target.port_widths.get(&symbol.name).copied();
                }
            }
        }
        // Include the entire input set. Type and constant definitions can
        // change hardware without having any generated declaration of their own.
        let mut inputs = sources
            .files()
            .iter()
            .map(SourceFile::from)
            .collect::<Vec<_>>();
        inputs.sort_by(|a, b| a.uri.cmp(&b.uri));
        Ok(RtlMap {
            kind: KIND.into(),
            schema_version: VERSION,
            top: modules
                .last()
                .filter(|_| target.top.is_some())
                .map(|m| m.name.clone()),
            mode: target.mode,
            parameters: target.parameters.clone(),
            source_comments: comments,
            layout,
            output: output.map(path_string).transpose()?,
            sources: inputs,
            modules,
        })
    }
}

impl From<&Text> for SourceFile {
    fn from(file: &Text) -> Self {
        Self {
            uri: file.artifact_uri().into(),
            sha256: sha256(file.text().as_bytes()),
            embedded_text: file.embedded_text().map(String::from),
        }
    }
}

impl RtlMap {
    /// Check that this map describes the loaded snapshot's actual output.
    /// Re-render entirely in memory without opening any map-provided path.
    /// The output destination remains a claim by the producer. Consumers
    /// opening a generated file must separately check its content digest.
    pub fn validate(&self, snapshot: &AnalysisSnapshot) -> Result<(), String> {
        if self.schema_version != VERSION || self.kind != KIND {
            return Err("unsupported Syl RTL source map kind or schema version".into());
        }
        let hwir = snapshot
            .hwir()
            .ok_or("missing hardware graph for source map validation")?;
        // Resolve the canonical selector using snapshot metadata. A map may
        // describe a top whose physical name is also an ambiguous short name.
        let selector = self.top.as_ref().map(|top| {
            self.modules
                .last()
                .filter(|m| &m.name == top && !m.canonical_path.is_empty())
                .map(|m| m.canonical_path.join("."))
                .unwrap_or_else(|| top.clone())
        });
        let top = selector.as_deref();
        let target = match self.mode {
            InstanceMode::Template => Target::template(top),
            InstanceMode::Concrete => {
                let top = top.ok_or("a concrete map requires a top")?;
                let (parameters, port_widths) =
                    instance::specialize(snapshot, top, &self.parameters)
                        .map_err(|e| e.to_string())?;
                Target {
                    top: Some(top.into()),
                    mode: self.mode,
                    parameters,
                    port_widths,
                }
            }
        };
        let backend = target.backend();
        let options = EmitOptions::new().with_source_comments(self.source_comments);
        let sources = snapshot.source_map();
        let lookup = SourceLookup(sources);
        let output = self.output.as_deref().map(Path::new);
        let combined;
        let split;
        let artifact = match self.layout {
            Layout::Combined => {
                combined = backend
                    .emit_mapped_with_options(hwir, top, &options, Some(&lookup))
                    .map_err(|error| error.to_string())?;
                Artifact::Combined(&combined)
            }
            Layout::Split => {
                split = match top {
                    Some(top) => {
                        backend.emit_top_files_with_options(hwir, top, &options, Some(&lookup))
                    }
                    None => backend.emit_files_with_options(hwir, &options, Some(&lookup)),
                }
                .map_err(|error| error.to_string())?;
                Artifact::Split(&split)
            }
        };
        let expected = artifact.build(sources, output, &target, self.source_comments)?;
        if *self != expected {
            return Err(
                "stale or inconsistent Syl RTL source map. Regenerate it with sylc emit".into(),
            );
        }
        Ok(())
    }
}

fn path_string(path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err("expected an absolute RTL output path".into());
    }
    path.to_str()
        .map(String::from)
        .ok_or_else(|| "RTL source maps require UTF-8 output paths".into())
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct GeneratedFile {
    file: Option<String>,
    text: Text,
    digest: String,
}

impl GeneratedFile {
    fn new(path: Option<&Path>, contents: &str) -> Result<Self, String> {
        // Convert lexically. Validation must never dereference a path from a map.
        let uri = path
            .map(Url::from_file_path)
            .transpose()
            .map_err(|_| "invalid absolute RTL output path")?;
        Ok(Self {
            file: path.map(path_string).transpose()?,
            text: Text::new(
                SourceId::new(0),
                uri.map(String::from).unwrap_or_default(),
                contents,
            ),
            digest: sha256(contents.as_bytes()),
        })
    }

    fn module(&self, sources: &SourceMap, map: &SvModuleMap) -> Module {
        Module {
            name: map.module_name().into(),
            canonical_path: map.canonical_path().to_vec(),
            file: self.file.clone(),
            uri: self.file.as_ref().map(|_| self.text.uri().into()),
            sha256: self.digest.clone(),
            symbols: map
                .symbols()
                .iter()
                .map(|symbol| self.symbol(sources, symbol))
                .collect(),
        }
    }

    fn symbol(&self, sources: &SourceMap, symbol: &SvSymbol) -> Symbol {
        let source = |id, start, end| {
            let file = sources.file(id)?;
            file.text().get(start..end)?;
            Some(location(file, start, end))
        };
        let origin = symbol.origin();
        Symbol {
            kind: symbol.kind().into(),
            name: symbol.name().into(),
            scope: symbol.scope().to_vec(),
            source_name: symbol.source_name().map(String::from),
            source: origin.and_then(|o| source(o.source(), o.span_start(), o.span_end())),
            generated: location(&self.text, symbol.start_byte(), symbol.end_byte()),
            expansion_stack: origin
                .into_iter()
                .flat_map(|o| o.expansion_stack())
                .map(|frame| Expansion {
                    callable: frame.callable().into(),
                    instance: frame.instance().into(),
                    source_name: frame.source_name().map(String::from),
                    source: source(frame.source(), frame.span_start(), frame.span_end()),
                })
                .collect(),
            width: symbol.width().map(String::from),
            effective_width: None,
            depth: symbol.depth().map(String::from),
            direction: symbol.direction().map(String::from),
            target: symbol.target().map(String::from),
            target_canonical_path: symbol.target_canonical_path().to_vec(),
            external: symbol.is_external_target(),
        }
    }
}

fn location(file: &Text, start_byte: usize, end_byte: usize) -> Location {
    let span = Span::new_in(file.id(), start_byte, end_byte);
    let range = file.utf16_range(span).expect("span belongs to this file");
    let position = |p: SourcePosition| Position {
        line: p.line,
        character: p.character,
    };
    Location {
        uri: (!file.artifact_uri().is_empty()).then(|| file.artifact_uri().into()),
        start_byte,
        end_byte,
        range: Range {
            start: position(range.start),
            end: position(range.end),
        },
    }
}

#[cfg(test)]
mod tests;
