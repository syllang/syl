//! CLI output outlives the snapshot and its temporary standard-library files.
//! The editor retains its original URI while the document is open.
use std::collections::BTreeMap;
use syl_session::hardware::{Inspection, SourceLocation};
use syl_span::SourceMap;

pub(super) fn stabilize(report: &mut Inspection, sources: &SourceMap) {
    let embedded = sources
        .files()
        .iter()
        .filter(|file| file.uri() != file.artifact_uri())
        .map(|file| (file.uri(), file.artifact_uri()))
        .collect::<BTreeMap<_, _>>();
    if embedded.is_empty() {
        return;
    }
    let resolve = |source: &mut Option<SourceLocation>| {
        if let Some(location) = source
            && let Some(&uri) = embedded.get(location.uri.as_str())
        {
            location.uri = uri.to_owned();
        }
    };
    for instance in &mut report.hierarchy {
        resolve(&mut instance.source);
        resolve(&mut instance.definition);
    }
    for signal in &mut report.signals {
        resolve(&mut signal.source);
        for edge in signal.drivers.iter_mut().chain(&mut signal.consumers) {
            resolve(&mut edge.source);
        }
    }
    for crossing in &mut report.cdc_edges {
        resolve(&mut crossing.source);
    }
    for path in &mut report.paths {
        for location in &mut path.locations {
            resolve(location);
        }
    }
}
