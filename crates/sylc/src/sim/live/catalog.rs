//! Metadata for exact lookups and discovery refers to the same concrete nets.
use super::request::Observations;
use serde::Serialize;
use serde_json::{Value as Json, json};
use syl_session::hardware::SourceLocation;
use syl_sim::{SignalId, SimDesign, live::SignalPaths};
use syl_span::SourceMap;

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
    kinds: Vec<Kind>,
    paths: SignalPaths<'d>,
}

impl<'d> Catalog<'d> {
    pub(super) fn new(design: &'d SimDesign, sources: &'d SourceMap) -> Self {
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
            sources,
            kinds,
            paths: SignalPaths::new(design),
        }
    }

    pub(super) fn resolve(&self, path: &str) -> Result<SignalId, String> {
        self.paths.resolve(path)
    }

    fn metadata(&self, id: SignalId) -> Json {
        let net = self.design.signal(id);
        let span = net.source.span();
        let source = self.sources.file(span.source).and_then(|file| {
            let mut source = SourceLocation::from_span(self.sources, span)?;
            source.uri = file.artifact_uri().to_owned();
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
