//! Join source origins to the snapshot's resolved HIR occurrences. This never
//! tokenizes an editor buffer or guesses references from identifier spelling.
use super::{EdgeKind, Result, SourceLocation, check, graph::Graph, project_error};
use crate::{AnalysisSnapshot, CancellationToken, DocumentUri};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use syl_sema::{HirFactId, SemanticResolution};
use syl_span::{SourcePosition, SourceRange, Span};

#[derive(Debug, Default)]
pub(super) struct CursorIndex(BTreeMap<String, Vec<Hit>>);

#[derive(Debug)]
struct Hit {
    range: SourceRange,
    bytes: usize,
    nodes: Arc<[usize]>,
}

impl CursorIndex {
    fn add(&mut self, location: &SourceLocation, nodes: Arc<[usize]>) {
        self.0.entry(location.uri.clone()).or_default().push(Hit {
            range: location.range,
            bytes: location.byte_end - location.byte_start,
            nodes,
        });
    }

    pub fn build(
        snapshot: &AnalysisSnapshot,
        graph: &Graph,
        token: &CancellationToken,
    ) -> Result<Self> {
        let mut result = Self::default();
        let mut declarations = BTreeMap::<&str, BTreeMap<usize, Vec<usize>>>::new();
        for (id, node) in graph.nodes.iter().enumerate() {
            check(token)?;
            if let Some(origin) = &node.signal.source {
                result.add(origin, Arc::from([id]));
                declarations
                    .entry(&origin.uri)
                    .or_default()
                    .entry(origin.byte_start)
                    .or_default()
                    .push(id);
            }
        }
        for edge in &graph.edges {
            // A next-state target has no HIR expression ID. Its statement
            // origin provides a fallback, superseded by precise RHS uses.
            if edge.kind == EdgeKind::Register
                && edge.is_data()
                && let Some(to) = edge.to
                && let Some(source) = &graph.sites[edge.site].source
            {
                result.add(source, Arc::from([to.node]));
            }
        }
        for file in snapshot.files() {
            let Some(groups) = declarations.get(file.uri_str()) else {
                continue;
            };
            let Some(analysis) = snapshot
                .hir_analysis_for_uri_with_token(file.uri(), token)
                .map_err(project_error)?
            else {
                continue;
            };
            let mut locals = BTreeMap::new();
            let mut record = |span: Span, nodes: Arc<[usize]>| {
                if let Some(source) = SourceLocation::from_span(snapshot.source_map(), span) {
                    result.add(&source, nodes);
                }
            };
            for local in analysis.design().locals() {
                check(token)?;
                if local.span.source != file.source_id() {
                    continue;
                }
                let ids = groups
                    .range(local.span.start..local.span.end)
                    .flat_map(|(_, ids)| ids.iter().copied())
                    .filter(|&id| {
                        let signal = &graph.nodes[id].signal;
                        signal
                            .source
                            .as_ref()
                            .is_some_and(|s| s.byte_end <= local.span.end)
                            && (signal.name == local.name
                                || signal.name.strip_prefix(&local.name).is_some_and(|tail| {
                                    tail.starts_with('.') || tail.starts_with('[')
                                }))
                    })
                    .collect::<Vec<_>>();
                if !ids.is_empty() {
                    let nodes: Arc<[usize]> = ids.into();
                    record(local.span, nodes.clone());
                    locals.insert(local.id, nodes);
                }
            }
            let resolved = |id| {
                let SemanticResolution::Local(local) =
                    analysis.resolution().get(HirFactId::Expr(id))?
                else {
                    return None;
                };
                locals.get(&local)
            };
            for expr in analysis.design().exprs() {
                check(token)?;
                if expr.span.source == file.source_id()
                    && let Some(ids) = resolved(expr.id)
                {
                    record(expr.span, ids.clone());
                }
            }
            for field in analysis.design().field_accesses() {
                check(token)?;
                if field.span.source != file.source_id() {
                    continue;
                }
                if let Some(ids) = resolved(field.base.id) {
                    let names = ids
                        .iter()
                        .copied()
                        .filter(|&id| {
                            graph.nodes[id]
                                .signal
                                .name
                                .rsplit_once('.')
                                .is_some_and(|(_, tail)| tail == field.field)
                        })
                        .collect::<Vec<_>>();
                    if !names.is_empty() {
                        record(field.span, names.into());
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn signals_at<'a>(
        &self,
        uri: &DocumentUri,
        position: SourcePosition,
        graph: &'a Graph,
    ) -> Vec<&'a str> {
        let Some(hits) = self.0.get(uri.as_str()) else {
            return Vec::new();
        };
        let key = |p: SourcePosition| (p.line, p.character);
        let mut best = usize::MAX;
        let mut matches = BTreeSet::new();
        for hit in hits {
            if hit.bytes > best
                || key(position) < key(hit.range.start)
                || key(position) >= key(hit.range.end)
            {
                continue;
            }
            if hit.bytes < best {
                matches.clear();
                best = hit.bytes;
            }
            matches.extend(hit.nodes.iter().map(|&id| graph.name(id)));
        }
        matches.into_iter().collect()
    }
}
