//! Join concrete, fully qualified hierarchy paths to this analysis snapshot.
//! Never guess an instance from a leaf name, a suffix, or a VCD code.
use super::{Result, TraceArgs, error, provenance, report::Report, rtl};
use crate::{
    instance::Concrete,
    project::{Analysis, missing_graph},
    source_map::{RtlMap, SourceFile},
};
use serde::Serialize;
use std::collections::BTreeMap;
use syl_session::hardware::SourceLocation;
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
    pub top: String,
    alternate_roots: Vec<String>,
    sources: &'a SourceMap,
    targets: BTreeMap<String, Target>,
    generated: BTreeMap<String, String>,
    map: Option<RtlMap>,
}

impl<'a> Links<'a> {
    pub fn new(
        analysis: &'a Analysis,
        options: &TraceArgs,
        target: Concrete<'_>,
    ) -> Result<(Self, SimDesign)> {
        let top = target.top()?;
        let snapshot = &analysis.snapshot;
        let hwir = snapshot.hwir().ok_or_else(missing_graph)?;
        // A modeled extern top has declared ports that can be linked to an
        // existing waveform. No model is started and no internal nets are inferred.
        let selected = hwir
            .select_top_including_extern(top)
            .map_err(|err| error(err.to_string()))?;
        analysis
            .resources
            .validate(&selected)
            .map_err(crate::instance::diagnostic)?;
        let module = selected.top();
        let mut alternate_roots = vec![module.name().to_owned(), module.canonical_path().join(".")];
        alternate_roots.dedup();
        alternate_roots.retain(|name| !name.is_empty() && name != top);
        let (design, bindings) = SimDesign::from_hwir_with_bindings_and_images(
            hwir,
            top,
            &target.parameters,
            |declared| analysis.read_image(declared),
        )
        .map_err(|e| analysis.load_error(e))?;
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
            let path = signal.source.path.clone();
            let rtl = index.signal(signal, physical)?;
            if rtl.path != path && generated.insert(rtl.path.clone(), path.clone()).is_some() {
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
        let links = Self {
            digest,
            top: top.to_owned(),
            alternate_roots,
            sources: snapshot.source_map(),
            targets,
            generated,
            map,
        };
        Ok((links, design))
    }

    pub fn resolve(&self, path: &str, width: u32, native: bool) -> Result<Option<&str>> {
        // The native writer uses the top spelling supplied to simulation.
        // Both the emitted module and its exact canonical Syl path identify this
        // same selected cell. No prefix outside that pair may be inferred.
        let mut candidate = self.targets.get_key_value(path);
        for root in &self.alternate_roots {
            if let Some(rest) = path
                .strip_prefix(root)
                .and_then(|text| text.strip_prefix('.'))
                && let Some(entry) = self.targets.get_key_value(&format!("{}.{rest}", self.top))
            {
                if candidate.is_some_and(|(name, _)| name != entry.0) {
                    return Err(error(format!("ambiguous VCD top and instance path {path}")));
                }
                candidate = Some(entry);
            }
        }
        if !native && let Some(generated) = self.generated.get(path) {
            if candidate.is_some_and(|(name, _)| name != generated) {
                return Err(error(format!(
                    "ambiguous native and generated VCD path {path}"
                )));
            }
            candidate = self.targets.get_key_value(generated);
        }
        let Some((name, target)) = candidate else {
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

    pub fn source(&self, span: Span, files: &mut BTreeMap<SourceId, SourceFile>) -> Result<Source> {
        Source::resolve(self.sources, span, files)
            .ok_or_else(|| error("cannot resolve the selected source range"))
    }

    pub fn generated(&self, path: &str) -> Option<rtl::Rtl> {
        self.map
            .as_ref()
            .and_then(|map| self.targets[path].rtl.location(map))
    }
}

#[cfg(test)]
mod tests;
