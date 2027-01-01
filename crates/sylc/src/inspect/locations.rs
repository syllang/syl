//! CLI output outlives the snapshot and its temporary standard-library files.
//! The editor retains its original URI while the document is open.
use std::collections::BTreeMap;
use syl_session::hardware::{CombinationalPath, Crossing, Instance, Signal, SourceLocation};
use syl_span::SourceMap;

pub(super) fn stabilize(
    sources: &SourceMap,
    hierarchy: &mut [Instance],
    signals: &mut [Signal],
    cdc_edges: &mut [Crossing],
    paths: &mut [CombinationalPath],
) {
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
    for instance in hierarchy {
        resolve(&mut instance.source);
        resolve(&mut instance.definition);
        for edge in &mut instance.assembly {
            resolve(&mut edge.offer);
            resolve(&mut edge.request);
        }
    }
    for signal in signals {
        resolve(&mut signal.source);
        for edge in signal.drivers.iter_mut().chain(&mut signal.consumers) {
            resolve(&mut edge.source);
        }
    }
    for crossing in cdc_edges {
        resolve(&mut crossing.source);
    }
    for path in paths {
        for location in &mut path.locations {
            resolve(location);
        }
    }
}
