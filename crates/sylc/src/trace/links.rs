//! Join concrete, fully qualified hierarchy paths to this analysis snapshot.
//! Never guess an instance from a leaf name, a suffix, or a VCD code.
use super::{Result, TraceArgs, error, provenance, report::Report};
use crate::{project::missing_graph, sim, source_map::sha256};
use serde::Serialize;
use std::collections::BTreeMap;
use syl_session::{AnalysisSnapshot, hardware::SourceLocation};
use syl_sim::SimDesign;
use syl_span::{SourceMap, Span};

#[derive(Serialize)]
pub(super) struct Source {
    #[serde(flatten)]
    pub location: SourceLocation,
    sha256: String,
}

struct Target {
    width: u32,
    span: Span,
}

pub(super) struct Links<'a> {
    pub digest: String,
    top: String,
    sources: &'a SourceMap,
    targets: BTreeMap<String, Target>,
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
        let design = SimDesign::from_hwir(hwir, selector, &params).map_err(sim::design_error)?;
        let digest =
            provenance::source_digest(snapshot, &design).map_err(|err| error(err.to_string()))?;
        let mut targets = BTreeMap::new();
        for signal in &design.signals {
            let path = &signal.source.path;
            let target = Target {
                width: signal.width,
                span: signal.source.span(),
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
        })
    }

    pub fn resolve(&self, path: &str, width: u32) -> Result<Option<&str>> {
        let Some((name, target)) = self.targets.get_key_value(path) else {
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
        let mut hashes = BTreeMap::new();
        for signal in &mut report.signals {
            let target = &self.targets[&signal.path];
            let Some(location) = SourceLocation::from_span(self.sources, target.span) else {
                continue;
            };
            let id = target.span.source;
            let file = self.sources.file(id).expect("checked source span");
            let hash = hashes
                .entry(id)
                .or_insert_with(|| sha256(file.text().as_bytes()));
            signal.source = Some(Source {
                location,
                sha256: hash.clone(),
            });
        }
    }

    pub fn span(&self, path: &str) -> Span {
        self.targets[path].span
    }
}
