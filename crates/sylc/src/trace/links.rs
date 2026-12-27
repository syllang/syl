//! Join concrete, fully qualified hierarchy paths to this analysis snapshot.
//! Never guess an instance from a leaf name, a suffix, or a VCD code.
use super::{Result, TraceArgs, error, provenance, report::Report, rtl};
use crate::{
    project::missing_graph,
    sim,
    source_map::{RtlMap, SourceFile},
};
use serde::Serialize;
use std::collections::BTreeMap;
use syl_session::{AnalysisSnapshot, hardware::SourceLocation};
use syl_sim::SimDesign;
use syl_span::{SourceId, SourceMap, Span};

#[derive(Serialize)]
pub(super) struct Source {
    #[serde(flatten)]
    pub location: SourceLocation,
    sha256: String,
}

impl Source {
    fn resolve(
        sources: &SourceMap,
        span: Span,
        files: &mut BTreeMap<SourceId, SourceFile>,
    ) -> Option<Self> {
        let mut location = SourceLocation::from_span(sources, span)?;
        let file = sources.file(span.source)?;
        let entry = files
            .entry(span.source)
            .or_insert_with(|| SourceFile::from(file));
        // The live editor location can point to a temporary library extraction.
        // Reports use the stable URI, just like the matching RTL source map.
        location.uri.clone_from(&entry.uri);
        Some(Self {
            location,
            sha256: entry.sha256.clone(),
        })
    }
}

struct Target {
    width: u32,
    span: Span,
    rtl: rtl::Binding,
}

pub(super) struct Links<'a> {
    pub digest: String,
    top: String,
    sources: &'a SourceMap,
    targets: BTreeMap<String, Target>,
    generated: BTreeMap<String, String>,
    map: Option<RtlMap>,
}

impl<'a> Links<'a> {
    pub fn new(snapshot: &'a AnalysisSnapshot, top: &str, options: &TraceArgs) -> Result<Self> {
        let hwir = snapshot.hwir().ok_or_else(missing_graph)?;
        let selected = hwir.select_top(top).map_err(|err| error(err.to_string()))?;
        let module = selected.top();
        let selector = if module.canonical_path().join(".") == top {
            top
        } else {
            module.name()
        };
        let params = sim::parameters(&options.params)?;
        let (design, bindings) = SimDesign::from_hwir_with_bindings(hwir, selector, &params)
            .map_err(sim::design_error)?;
        let map = options
            .source_map
            .as_deref()
            .map(|path| rtl::load(path, module.name(), snapshot))
            .transpose()?;
        let index = rtl::Index::new(&design, &bindings, map.as_ref())?;
        let digest =
            provenance::source_digest(snapshot, &design).map_err(|err| error(err.to_string()))?;
        let mut targets = BTreeMap::new();
        let mut generated = BTreeMap::new();
        for (signal, physical) in design.signals.iter().zip(&bindings.signals) {
            let path = &signal.source.path;
            let rtl = index.signal(signal, physical)?;
            if rtl.path != *path && generated.insert(rtl.path.clone(), path.clone()).is_some() {
                return Err(error(format!(
                    "ambiguous generated signal path {}",
                    rtl.path
                )));
            }
            let target = Target {
                width: signal.width,
                span: signal.source.span(),
                rtl,
            };
            if targets.insert(path.clone(), target).is_some() {
                return Err(error(format!("ambiguous Syl signal path {path}")));
            }
        }
        Ok(Self {
            digest,
            top: selector.to_owned(),
            sources: snapshot.source_map(),
            targets,
            generated,
            map,
        })
    }

    pub fn resolve(&self, path: &str, width: u32, native: bool) -> Result<Option<&str>> {
        let name = if !native && let Some(name) = self.generated.get(path) {
            if self.targets.contains_key(path) {
                return Err(error(format!(
                    "ambiguous native and generated VCD path {path}"
                )));
            }
            name
        } else {
            path
        };
        let Some((name, target)) = self.targets.get_key_value(name) else {
            return Ok(None);
        };
        if target.width != width {
            return Err(error(format!(
                "{path} has {width} VCD bits but the selected design requires {}",
                target.width
            )));
        }
        Ok(Some(name))
    }

    pub fn annotate(&self, report: &mut Report) {
        report.top = Some(self.top.clone());
        let mut files = BTreeMap::new();
        for signal in &mut report.signals {
            let target = &self.targets[&signal.path];
            signal.rtl = self.map.as_ref().and_then(|map| target.rtl.location(map));
            signal.source = Source::resolve(self.sources, target.span, &mut files);
        }
        report.sources = files.into_values().collect();
        report.sources.sort_unstable_by(|a, b| a.uri.cmp(&b.uri));
    }

    pub fn span(&self, path: &str) -> Span {
        self.targets[path].span
    }
}

#[cfg(test)]
mod tests;
