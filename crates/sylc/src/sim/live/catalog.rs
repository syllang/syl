//! Metadata for exact lookups and discovery refers to the same concrete nets.
use super::request::Observations;
use serde::Serialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use syl_session::{AnalysisSnapshot, hardware::SourceLocation};
use syl_sim::{
    SignalId, SimDesign,
    live::{MemoryPaths, SignalPaths},
};
use syl_span::{SourceId, SourceMap, Span};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Port,
    Register,
    Signal,
}

pub(super) struct Catalog<'d> {
    design: &'d SimDesign,
    sources: &'d SourceMap,
    uris: BTreeMap<SourceId, String>,
    kinds: Vec<Kind>,
    paths: SignalPaths<'d>,
    pub(super) memories: MemoryPaths<'d>,
}

impl<'d> Catalog<'d> {
    pub(super) fn new(design: &'d SimDesign, snapshot: &'d AnalysisSnapshot) -> Self {
        // The resolver validates each segment as an ASCII identifier. Keep
        // recordings portable even when source files move to a new checkout.
        let uris = snapshot
            .files()
            .iter()
            .map(|file| {
                let module = match file.module_path() {
                    [] => "@root".to_owned(),
                    parts => parts.join("/"),
                };
                (file.source_id(), format!("syl-module:///{module}.syl"))
            })
            .collect();
        let mut kinds = vec![Kind::Signal; design.signals.len()];
        for instance in &design.instances {
            for port in &instance.ports {
                kinds[port.signal.0] = Kind::Port;
            }
        }
        for reg in &design.regs {
            kinds[reg.signal.0] = Kind::Register;
        }
        Self {
            design,
            sources: snapshot.source_map(),
            uris,
            kinds,
            paths: SignalPaths::new(design),
            memories: MemoryPaths::new(design),
        }
    }

    pub(super) fn resolve(&self, path: &str) -> Result<SignalId, String> {
        self.paths.resolve(path)
    }

    pub(super) fn diagnostic_location(&self, span: Span) -> Option<Json> {
        let file = self.sources.file(span.source)?;
        let uri = self.uris.get(&span.source)?;
        let (line, column) = crate::diagnostics::source_position(file, span);
        Some(json!({
            "uri":uri, "line":line, "column":column,
            "byte_start":span.start, "byte_end":span.end
        }))
    }

    fn metadata(&self, id: SignalId) -> Json {
        let net = self.design.signal(id);
        let span = net.source.span();
        let source = self.uris.get(&span.source).and_then(|uri| {
            let mut source = SourceLocation::from_span(self.sources, span)?;
            source.uri.clone_from(uri);
            Some(source)
        });
        json!({"path":net.source.path, "width":net.width, "kind":self.kinds[id.0],"source":source})
    }

    pub(super) fn describe(&self, paths: Observations) -> Json {
        let signals: Vec<_> = paths.into_iter().map(|(_, id)| self.metadata(id)).collect();
        json!({"ok":true,"signals":signals})
    }

    pub(super) fn page(&self, prefix: &str, offset: usize, limit: usize) -> Json {
        let root = format!("{}.", self.design.instances[0].source.path);
        let mut matching = self
            .design
            .signals
            .iter()
            .enumerate()
            .filter_map(|(index, net)| {
                let path = &net.source.path;
                let id = SignalId(index);
                let matches = path.starts_with(prefix)
                    || path
                        .strip_prefix(&root)
                        .is_some_and(|s| s.starts_with(prefix));
                // Only advertise canonical names that can be passed straight to read.
                (matches && self.resolve(path) == Ok(id)).then_some(id)
            })
            .skip(offset);
        let signals: Vec<_> = matching
            .by_ref()
            .take(limit)
            .map(|id| self.metadata(id))
            .collect();
        let next = matching.next().map(|_| offset + signals.len());
        json!({"ok":true,"signals":signals,"next_offset":next})
    }
}
