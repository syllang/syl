mod connections;
mod reads;

use super::graph::{Channel, Graph, Site};
use super::{
    Bindings, CrossingEvidence, CrossingKind, HardwareError, Instance, InstanceKind, Latency,
    LatencyReason, ParamValue, Reset, ResetMode, ResetPolarity, Result, Signal, SignalKind,
    SourceLocation, check,
};
use crate::CancellationToken;
use std::{collections::BTreeMap, rc::Rc};
use syl_elab::{
    HardwareMetadata,
    specialization::{self, Generate, SourceName, dimension, eval},
};
use syl_hw::{
    HwDirection, HwItem, HwOrigin, HwPortDomain, HwResetMode, HwResetPolarity, HwSelection,
    ParametricHwDesign, ParametricHwItem, ParametricHwModule,
};
use syl_sema::SummaryCdcKind;
use syl_span::{SourceMap, Span};

type Hierarchy = BTreeMap<String, Instance>;

impl<'a, 'hw> Builder<'a, 'hw> {
    pub(super) fn new(
        design: &'a ParametricHwDesign,
        selection: &'a HwSelection<'hw>,
        metadata: &'a HardwareMetadata,
        map: &'a SourceMap,
        token: &'a CancellationToken,
    ) -> Result<Self> {
        // An in-place callee no longer has an instance edge in HWIR. Keep only
        // unique names for definition lookup; its expansion site is always retained.
        let mut inline = BTreeMap::new();
        for module in design.modules() {
            check(token)?;
            let key = module
                .canonical_path()
                .last()
                .map_or(module.name(), String::as_str);
            inline
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(module));
        }
        Ok(Self {
            selection,
            metadata,
            map,
            token,
            inline,
            graph: Graph::default(),
            hierarchy: Hierarchy::new(),
            pending: Vec::new(),
            remaining: 1_000_000,
        })
    }
    pub(super) fn specialize(
        mut self,
        top: &str,
        parameters: &Bindings,
    ) -> Result<(Graph, Hierarchy)> {
        let root = self.module(self.selection.top(), top.to_owned(), parameters, None)?;
        self.pending.push(root);
        // Placed modules are expanded iteratively. Each generated specialization
        // carries a finite ancestor chain, so legal parameter recursion can shrink.
        while let Some(mut scope) = self.pending.pop() {
            self.block(scope.module.items(), &mut scope)?;
        }
        self.graph.finalize_paths()?;
        Ok((self.graph, self.hierarchy))
    }
}

pub(super) struct Builder<'a, 'hw> {
    selection: &'a HwSelection<'hw>,
    metadata: &'a HardwareMetadata,
    map: &'a SourceMap,
    token: &'a CancellationToken,
    inline: BTreeMap<&'a str, Option<&'a ParametricHwModule>>,
    graph: Graph,
    hierarchy: Hierarchy,
    pending: Vec<Scope<'hw>>,
    remaining: usize,
}

#[derive(Clone)]
struct Scope<'hw> {
    module: &'hw ParametricHwModule,
    instance: String,
    params: Bindings,
    names: BTreeMap<String, usize>,
    generates: Vec<Generate>,
    ancestors: Rc<Ancestor>,
}

struct Placement<'a> {
    parent: String,
    origin: &'a HwOrigin,
    ancestors: Rc<Ancestor>,
}

struct Ancestor {
    module: String,
    params: Bindings,
    parent: Option<Rc<Ancestor>>,
}

impl Scope<'_> {
    fn resolve(&self, name: &str) -> Result<usize> {
        self.names.get(name).copied().ok_or_else(|| {
            HardwareError::InvalidDesign(format!("unknown net `{}.{name}`", self.instance))
        })
    }

    fn source(&self, name: &str, origin: &HwOrigin) -> SourceName {
        SourceName::from_physical(&self.instance, &self.generates, name, origin)
    }

    fn binding(&self, name: &str, origin: &HwOrigin) -> SourceName {
        SourceName::from_binding(&self.instance, &self.generates, name, origin)
    }
}

impl<'hw> Builder<'_, 'hw> {
    fn charge(&mut self, amount: usize) -> Result<()> {
        check(self.token)?;
        self.remaining = self
            .remaining
            .checked_sub(amount)
            .ok_or(HardwareError::LimitExceeded("specialization work"))?;
        Ok(())
    }

    fn location(&self, origin: &HwOrigin) -> Option<SourceLocation> {
        SourceLocation::from_span(
            self.map,
            Span::new_in(origin.source(), origin.span_start(), origin.span_end()),
        )
    }

    fn module(
        &mut self,
        module: &'hw ParametricHwModule,
        path: String,
        overrides: &Bindings,
        placement: Option<Placement<'_>>,
    ) -> Result<Scope<'hw>> {
        let (parent, origin, ancestors) = match placement {
            Some(site) => (Some(site.parent), Some(site.origin), Some(site.ancestors)),
            None => (None, module.origin(), None),
        };
        self.charge(1 + module.ports().len() + path.len())?;
        let params =
            specialization::bindings(module, overrides).map_err(HardwareError::InvalidDesign)?;
        let mut ancestor = ancestors.as_deref();
        let mut depth = 0;
        while let Some(current) = ancestor {
            if current.module == module.name() && current.params == params {
                return Err(HardwareError::InvalidDesign(format!(
                    "recursive instance `{path}`"
                )));
            }
            depth += 1;
            if depth >= 128 {
                return Err(HardwareError::LimitExceeded("instance depth"));
            }
            ancestor = current.parent.as_deref();
        }
        let top = parent.is_none();
        let instance = Instance {
            id: path.clone(),
            parent,
            kind: if module.is_extern() {
                InstanceKind::Extern
            } else {
                InstanceKind::Module
            },
            module: module.name().to_owned(),
            canonical_path: Some(module.canonical_path().join(".")),
            assembly: self
                .metadata
                .bindings()
                .iter()
                .filter(|edge| edge.owner.as_slice() == module.canonical_path())
                .map(|edge| super::AssemblyBinding {
                    priority: edge.priority,
                    capacity: edge.capacity,
                    rejected: edge.rejected.clone(),
                    key: edge.key.clone(),
                    src: edge.src.clone(),
                    dst: edge.dst.clone(),
                    offer: SourceLocation::from_span(self.map, edge.offer),
                    request: SourceLocation::from_span(self.map, edge.request),
                })
                .collect(),
            parameters: params.clone(),
            source: origin.and_then(|origin| self.location(origin)),
            definition: module.origin().and_then(|origin| self.location(origin)),
        };
        if self.hierarchy.insert(path.clone(), instance).is_some() {
            return Err(HardwareError::InvalidDesign(format!(
                "duplicate instance `{path}`"
            )));
        }
        let mut scope = Scope {
            module,
            instance: path,
            ancestors: Rc::new(Ancestor {
                module: module.name().to_owned(),
                params: params.clone(),
                parent: ancestors,
            }),
            params,
            names: BTreeMap::new(),
            generates: Vec::new(),
        };
        for port in module.ports() {
            let kind = match port.direction() {
                HwDirection::In => SignalKind::Input,
                HwDirection::Out => SignalKind::Output,
                HwDirection::InOut => SignalKind::Inout,
                _ => {
                    return Err(HardwareError::InvalidDesign(
                        "unrecognized port direction".into(),
                    ));
                }
            };
            let origin = port.origin().ok_or(HardwareError::Unavailable)?;
            let name = scope.source(port.source_name(), origin);
            self.declare(
                &mut scope,
                Declaration {
                    name,
                    physical: port.name(),
                    width: port.width(),
                    kind,
                    origin,
                    domain: port.domain(),
                    depth: None,
                    top,
                },
            )?;
        }
        if module.is_extern() {
            self.external(&scope)?;
        }
        for channel in self.metadata.cdc_crossings(module.canonical_path()) {
            let kind = match channel.kind() {
                SummaryCdcKind::TwoFlopSync => CrossingKind::TwoFlopSync,
                SummaryCdcKind::Handshake => CrossingKind::Handshake,
                SummaryCdcKind::AsyncFifo => CrossingKind::AsyncFifo,
                _ => CrossingKind::Custom,
            };
            let site = self.graph.sites.len();
            self.graph.sites.push(Site {
                source: module.origin().and_then(|o| self.location(o)),
                expansions: Vec::new(),
            });
            self.graph.channels.push(Channel {
                from: scope.resolve(channel.input_port())?,
                to: scope.resolve(channel.output_port())?,
                clock: scope.resolve(channel.dst_clock())?,
                evidence: if module.is_extern() {
                    CrossingEvidence::TrustedExtern
                } else {
                    CrossingEvidence::CheckedSource
                },
                kind,
                site,
            });
        }
        Ok(scope)
    }

    fn expansions(
        &mut self,
        scope: &Scope<'_>,
        origin: &HwOrigin,
        name: &SourceName,
    ) -> Result<String> {
        let mut parent = scope.instance.clone();
        for (frame, id) in origin.expansion_stack().iter().zip(&name.expansions) {
            self.charge(1)?;
            if !self.hierarchy.contains_key(id) {
                let module = self.inline.get(frame.callable()).copied().flatten();
                let item = Instance {
                    id: id.clone(),
                    parent: Some(parent),
                    kind: InstanceKind::Inline,
                    module: frame.callable().to_owned(),
                    canonical_path: module.map(|m| m.canonical_path().join(".")),
                    assembly: Vec::new(),
                    parameters: Bindings::new(),
                    source: SourceLocation::from_span(
                        self.map,
                        Span::new_in(frame.source(), frame.span_start(), frame.span_end()),
                    ),
                    definition: module
                        .and_then(|m| m.origin())
                        .and_then(|o| self.location(o)),
                };
                self.hierarchy.insert(id.clone(), item);
            }
            parent = id.clone();
        }
        Ok(parent)
    }

    fn declare(&mut self, scope: &mut Scope<'_>, decl: Declaration<'_>) -> Result<()> {
        self.charge(1 + decl.name.path.len())?;
        let instance = self.expansions(scope, decl.origin, &decl.name)?;
        let width = dimension(decl.width, &scope.params).map_err(HardwareError::InvalidDesign)?;
        let mut signal = Signal {
            id: decl.name.path,
            name: decl.name.name,
            instance,
            physical_name: decl.physical.to_owned(),
            kind: decl.kind,
            width,
            depth: decl.depth,
            source: self.location(decl.origin),
            is_clock: false,
            domain: None,
            clocks: Vec::new(),
            unknown_clock: false,
            reset: None,
            latency: Latency::unknown(LatencyReason::Undriven),
            drivers: Vec::new(),
            consumers: Vec::new(),
        };
        match decl.domain {
            HwPortDomain::Data => {}
            HwPortDomain::Clock { name } => {
                signal.is_clock = true;
                signal.domain.clone_from(name);
            }
            HwPortDomain::Reset {
                name,
                mode,
                polarity,
            } => {
                signal.domain.clone_from(name);
                signal.reset = Some(reset(&signal.id, *mode, *polarity)?);
            }
            _ => {
                return Err(HardwareError::InvalidDesign(
                    "unrecognized control net".into(),
                ));
            }
        }
        let id = self.graph.add(signal, decl.top, scope.module.is_extern())?;
        if scope.names.insert(decl.physical.to_owned(), id).is_some() {
            return Err(HardwareError::InvalidDesign(format!(
                "duplicate net `{}.{}`",
                scope.instance, decl.physical
            )));
        }
        Ok(())
    }

    fn block(&mut self, items: &[ParametricHwItem], scope: &mut Scope<'hw>) -> Result<()> {
        if scope.generates.len() > 48 {
            return Err(HardwareError::LimitExceeded("generate nesting"));
        }
        self.charge(items.len() + 1)?;
        // Declare nets before following forward references, including next state.
        for entry in items {
            let ParametricHwItem::Core { item, origin } = entry else {
                continue;
            };
            let (physical, width, kind, domain, depth) = match item {
                HwItem::StaticParam { name, value } => {
                    let n = eval(value, &scope.params).map_err(HardwareError::InvalidDesign)?;
                    scope.params.insert(name.clone(), ParamValue::Nat(n));
                    continue;
                }
                HwItem::SignalDecl { name, width } => {
                    (name, width, SignalKind::Wire, &HwPortDomain::Data, None)
                }
                HwItem::ControlSignalDecl {
                    name,
                    width,
                    domain,
                } => (name, width, SignalKind::Wire, domain, None),
                HwItem::StorageDecl { name, width } => {
                    (name, width, SignalKind::Register, &HwPortDomain::Data, None)
                }
                HwItem::MemoryDecl {
                    name,
                    elem_width,
                    depth,
                    ..
                } => (
                    name,
                    elem_width,
                    SignalKind::Memory,
                    &HwPortDomain::Data,
                    Some(dimension(depth, &scope.params).map_err(HardwareError::InvalidDesign)?),
                ),
                _ => continue,
            };
            let name = scope.source(physical, origin);
            self.declare(
                scope,
                Declaration {
                    name,
                    physical,
                    width,
                    kind,
                    origin,
                    domain,
                    depth,
                    top: false,
                },
            )?;
        }
        for entry in items {
            check(self.token)?;
            match entry {
                ParametricHwItem::Core { item, origin } => self.core(scope, item, origin)?,
                ParametricHwItem::StaticIf {
                    cond,
                    label,
                    then_items,
                    else_items,
                    ..
                } => {
                    let condition =
                        eval(cond, &scope.params).map_err(HardwareError::InvalidDesign)?;
                    let mut nested = scope.clone();
                    nested.generates.push(Generate {
                        label: label.clone(),
                        iteration: None,
                    });
                    self.block(
                        if condition != 0 {
                            then_items
                        } else {
                            else_items
                        },
                        &mut nested,
                    )?;
                }
                ParametricHwItem::StaticFor {
                    index,
                    start,
                    end,
                    label,
                    items,
                    ..
                } => {
                    let start = eval(start, &scope.params).map_err(HardwareError::InvalidDesign)?;
                    let end = eval(end, &scope.params).map_err(HardwareError::InvalidDesign)?;
                    if end.saturating_sub(start) > self.remaining as u64 {
                        return Err(HardwareError::LimitExceeded("generate iteration"));
                    }
                    for n in start..end {
                        self.charge(1 + scope.params.len() + scope.names.len())?;
                        let mut nested = scope.clone();
                        nested.params.insert(index.clone(), ParamValue::Nat(n));
                        nested.generates.push(Generate {
                            label: format!("{label}[{n}]"),
                            iteration: Some((index.clone(), n)),
                        });
                        self.block(items, &mut nested)?;
                    }
                }
                _ => return Err(HardwareError::InvalidDesign("unsupported generate".into())),
            }
        }
        Ok(())
    }
}

struct Declaration<'a> {
    name: SourceName,
    physical: &'a str,
    width: &'a str,
    kind: SignalKind,
    origin: &'a HwOrigin,
    domain: &'a HwPortDomain,
    depth: Option<u32>,
    top: bool,
}

fn reset(signal: &str, mode: HwResetMode, polarity: HwResetPolarity) -> Result<Reset> {
    let mode = match mode {
        HwResetMode::Sync => ResetMode::Sync,
        HwResetMode::Async => ResetMode::Async,
        _ => {
            return Err(HardwareError::InvalidDesign(
                "unsupported reset mode".into(),
            ));
        }
    };
    let polarity = match polarity {
        HwResetPolarity::ActiveHigh => ResetPolarity::ActiveHigh,
        HwResetPolarity::ActiveLow => ResetPolarity::ActiveLow,
        _ => {
            return Err(HardwareError::InvalidDesign(
                "unsupported reset polarity".into(),
            ));
        }
    };
    Ok(Reset {
        signal: signal.to_owned(),
        mode,
        polarity,
    })
}
