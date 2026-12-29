mod expand;
mod expr;
mod items;

use crate::{
    constant::{Bindings, Result, dimension, invalid},
    design::*,
};
use expand::{Block, Budget};
use std::collections::{BTreeMap, BTreeSet};
use syl_elab::specialization::{self, Generate, SourceName};
use syl_hw::{
    HwDirection, HwExpr, HwInstance, HwOrigin, HwPortDomain, HwSelection, ParametricHwDesign,
    ParametricHwModule,
};

pub(crate) fn concretize(
    hw: &ParametricHwDesign,
    top: &str,
    params: &Bindings,
    physical: Option<&mut PhysicalBindings>,
) -> Result<SimDesign> {
    let selection = hw
        .select_top_including_extern(top)
        .map_err(|error| SimError::Invalid(error.to_string()))?;
    let module = selection.top();
    let origin = module
        .origin()
        .ok_or_else(|| SimError::Invalid(format!("missing origin for {top}")))?;
    let mut lower = Lower {
        selection,
        design: SimDesign::default(),
        physical,
        active: BTreeSet::new(),
        budget: Budget::default(),
        templates: BTreeMap::new(),
        clocks: BTreeMap::new(),
        resets: BTreeMap::new(),
        paths: BTreeSet::new(),
    };
    if let Some(physical) = &mut lower.physical {
        physical.instances.push(PhysicalBinding {
            name: module.name().into(),
            scopes: Vec::new(),
        });
    }
    let root = lower.instance(
        module,
        Placement {
            parent: None,
            path: top.into(),
            name: top.into(),
            origin,
            params: params.clone(),
            connections: BTreeMap::new(),
        },
    )?;
    lower.expand(root)?;
    let mut design = lower.design;
    specialization::qualify_local_paths(
        design
            .signals
            .iter_mut()
            .map(|s| &mut s.source)
            .chain(design.memories.iter_mut().map(|m| &mut m.source))
            .map(|s| (&mut s.path, s.name.as_str(), Some(s.origin.span_start()))),
    )
    .map_err(SimError::Invalid)?;
    for reg in &mut design.regs {
        reg.source
            .path
            .clone_from(&design.signals[reg.signal.0].source.path);
    }
    design.comb_eval_order = crate::schedule::order(&mut design)?;
    Ok(design)
}

struct Lower<'a> {
    selection: HwSelection<'a>,
    design: SimDesign,
    physical: Option<&'a mut PhysicalBindings>,
    active: BTreeSet<TemplateId>,
    budget: Budget,
    templates: BTreeMap<(&'a str, Bindings), TemplateId>,
    paths: BTreeSet<String>,
    clocks: BTreeMap<SignalId, DomainId>,
    resets: BTreeMap<SignalId, ResetId>,
}

struct Placement<'a> {
    parent: Option<InstanceId>,
    path: String,
    name: String,
    origin: &'a HwOrigin,
    params: Bindings,
    connections: BTreeMap<String, SimExpr>,
}

#[derive(Clone)]
struct Scope {
    instance: InstanceId,
    path: String,
    params: Bindings,
    generates: Vec<Generate>,
    physical_scopes: Option<Vec<GenerateScope>>,
    declarations: BTreeSet<String>,
    signals: BTreeMap<String, SimTarget>,
    memories: BTreeMap<String, MemId>,
}

impl Scope {
    // Inherited bindings remain visible until a local declaration shadows them.
    // A duplicate in the same generate block remains an error.
    fn nested(&self, generate: Generate, physical: impl FnOnce() -> GenerateScope) -> Self {
        let mut nested = self.clone();
        nested.generates.push(generate);
        if let Some(scopes) = &mut nested.physical_scopes {
            scopes.push(physical());
        }
        nested.declarations.clear();
        nested
    }

    fn physical_binding(&self, name: &str) -> PhysicalBinding {
        PhysicalBinding {
            name: name.to_owned(),
            scopes: self
                .physical_scopes
                .as_ref()
                .expect("physical capture enabled")
                .clone(),
        }
    }

    fn declare(&mut self, name: &str, kind: &str) -> Result<()> {
        if !self.declarations.insert(name.into()) {
            return invalid(format!("duplicate {kind} {}.{name}", self.path));
        }
        self.signals.remove(name);
        self.memories.remove(name);
        Ok(())
    }

    fn source(&self, physical: &str, origin: &HwOrigin) -> SourceLocation {
        self.location(
            SourceName::from_physical(&self.path, &self.generates, physical, origin),
            origin,
        )
    }

    fn binding(&self, name: &str, origin: &HwOrigin) -> SourceLocation {
        self.location(
            SourceName::from_binding(&self.path, &self.generates, name, origin),
            origin,
        )
    }

    fn location(&self, name: SourceName, origin: &HwOrigin) -> SourceLocation {
        SourceLocation {
            instance: self.instance,
            path: name.path,
            name: name.name,
            origin: origin.clone(),
        }
    }

    fn memory(&self, name: &str) -> Result<MemId> {
        self.memories
            .get(name)
            .copied()
            .ok_or_else(|| SimError::Invalid(format!("unknown memory {}.{name}", self.path)))
    }
}

impl SimTarget {
    pub(crate) fn whole(signal: SignalId) -> Self {
        Self {
            signal,
            selectors: Vec::new(),
        }
    }
}

impl SimExpr {
    fn as_target(&self) -> Result<&SimTarget> {
        if let Self::Read(target) = self {
            Ok(target)
        } else {
            invalid(format!("expected assignable signal, found {self:?}"))
        }
    }
    fn signal(&self) -> Result<SignalId> {
        let target = self.as_target()?;
        if target.selectors.is_empty() {
            Ok(target.signal)
        } else {
            invalid("expected whole signal")
        }
    }
}

impl<'a> Lower<'a> {
    fn template(&mut self, module: &'a ParametricHwModule, params: &Bindings) -> TemplateId {
        // Selection guarantees unique emitted names, including older hand-built
        // HWIR in which more than one module can have an empty canonical path.
        let families = &mut self.design.families;
        *self
            .templates
            .entry((module.name(), params.clone()))
            .or_insert_with(|| {
                let template = TemplateId(families.len());
                families.push(InstanceFamily {
                    module: if module.canonical_path().is_empty() {
                        vec![module.name().to_owned()]
                    } else {
                        module.canonical_path().to_vec()
                    },
                    parameters: params.clone(),
                    members: Vec::new(),
                });
                template
            })
    }

    fn instance(
        &mut self,
        module: &'a ParametricHwModule,
        place: Placement<'_>,
    ) -> Result<Block<'a>> {
        self.budget
            .instance(self.active.len(), module, &place.path)?;
        let params = specialization::bindings(module, &place.params).map_err(SimError::Invalid)?;
        let template = self.template(module, &params);
        if !self.active.insert(template) {
            return invalid(format!("recursive instance {}", place.path));
        }
        if !self.paths.insert(place.path.clone()) {
            return invalid(format!("duplicate instance {}", place.path));
        }
        let id = InstanceId(self.design.instances.len());
        self.design.families[template.0].members.push(id);
        let source = SourceLocation {
            instance: id,
            path: place.path.clone(),
            name: place.name,
            origin: place.origin.clone(),
        };
        self.design.instances.push(SimInstance {
            source,
            parent: place.parent,
            template,
            ports: Vec::new(),
        });
        let mut scope = Scope {
            instance: id,
            path: place.path,
            params,
            generates: Vec::new(),
            physical_scopes: self.physical.as_ref().map(|_| Vec::new()),
            declarations: BTreeSet::new(),
            signals: BTreeMap::new(),
            memories: BTreeMap::new(),
        };
        let mut connections = place.connections;
        let mut extern_ports = Vec::new();
        for p in module.ports() {
            let actual = connections.remove(p.name());
            let origin = p
                .origin()
                .ok_or_else(|| SimError::Invalid(format!("missing port origin {}", p.name())))?;
            let width = dimension(p.width(), &scope.params)?;
            let source = scope.source(p.source_name(), origin);
            let signal = self.declare(&mut scope, p.name(), width, source)?;
            self.design.instances[id.0].ports.push(SimPort {
                signal,
                direction: p.direction(),
                name: p.name().into(),
            });
            self.domain(signal, p.domain(), actual.as_ref())?;
            if let Some(actual) = actual {
                let local = SimTarget::whole(signal);
                match p.direction() {
                    HwDirection::In => self.design.comb.push(CombAssign {
                        span: self.design.signal(signal).source.span(),
                        target: local,
                        value: actual.clone(),
                    }),
                    HwDirection::Out => self.design.comb.push(CombAssign {
                        span: self.design.signal(signal).source.span(),
                        target: actual.as_target()?.clone(),
                        value: SimExpr::Read(local),
                    }),
                    HwDirection::InOut => {
                        let target = actual.as_target()?.clone();
                        self.design.signals[signal.0].alias = Some(target);
                    }
                    _ => return invalid("unsupported port direction"),
                }
                extern_ports.push((signal, actual));
            }
        }
        if let Some(name) = connections.keys().next() {
            return invalid(format!("unknown formal {}.{name}", scope.path));
        }
        let items = if module.is_extern() {
            self.design.externs.push(SimExternInstance {
                clocks: self.design.instances[id.0]
                    .ports
                    .iter()
                    .filter(|p| self.clocks.contains_key(&p.signal))
                    .map(|p| p.signal)
                    .collect(),
                instance: id,
                connections: extern_ports,
            });
            &[]
        } else {
            module.items()
        };
        self.block(Some(template), items, scope)
    }

    fn declare(
        &mut self,
        scope: &mut Scope,
        physical: &str,
        width: u32,
        source: SourceLocation,
    ) -> Result<SignalId> {
        let id = SignalId(self.design.signals.len());
        scope.declare(physical, "signal")?;
        scope.signals.insert(physical.into(), SimTarget::whole(id));
        if let Some(bindings) = &mut self.physical {
            bindings.signals.push(scope.physical_binding(physical));
        }
        self.design.signals.push(SimSignal {
            source,
            width,
            alias: None,
        });
        Ok(id)
    }

    fn domain(
        &mut self,
        signal: SignalId,
        domain: &HwPortDomain,
        actual: Option<&SimExpr>,
    ) -> Result<()> {
        let source = actual.map(SimExpr::signal);
        match domain {
            HwPortDomain::Data => {}
            HwPortDomain::Clock { name } => {
                let source = source.transpose()?.unwrap_or(signal);
                let id = *self.clocks.entry(source).or_insert_with(|| {
                    let id = DomainId(self.design.clocks.len());
                    self.design.clocks.push(ClockDomain {
                        signal: source,
                        name: name.clone(),
                    });
                    id
                });
                self.clocks.insert(signal, id);
            }
            HwPortDomain::Reset {
                name,
                mode,
                polarity,
            } => {
                let source = source.transpose()?.unwrap_or(signal);
                let id = *self.resets.entry(source).or_insert_with(|| {
                    let id = ResetId(self.design.resets.len());
                    self.design.resets.push(ResetDomain {
                        signal: source,
                        name: name.clone(),
                        mode: *mode,
                        polarity: *polarity,
                    });
                    id
                });
                let parent = &self.design.resets[id.0];
                if parent.mode != *mode || parent.polarity != *polarity {
                    return invalid("incompatible reset port domains");
                }
                self.resets.insert(signal, id);
            }
            _ => return invalid("unsupported port domain"),
        }
        Ok(())
    }

    fn child(
        &mut self,
        instance: &HwInstance,
        origin: &HwOrigin,
        scope: &Scope,
    ) -> Result<Block<'a>> {
        let module = self
            .selection
            .target(instance)
            .map_err(|error| SimError::Invalid(error.to_string()))?;
        let source = match origin.source_field() {
            Some(binding) => scope.binding(binding, origin),
            None => scope.source(instance.source_name(), origin),
        };
        let path = source.path;
        let name = source.name;
        let params = specialization::instance_parameters(module, instance, &scope.params, &path)
            .map_err(SimError::Invalid)?;
        let mut connections = BTreeMap::new();
        for c in instance.connections() {
            let output = matches!(
                c.actual(),
                HwExpr::Index { .. } | HwExpr::IndexedPartSelect { .. } | HwExpr::Slice { .. }
            ) && module
                .ports()
                .iter()
                .any(|p| p.name() == c.formal() && p.direction() == HwDirection::Out);
            let actual = if output {
                self.destination(c.actual(), scope)?
            } else {
                self.expression(c.actual(), scope)?
            };
            connections.insert(c.formal().into(), actual);
        }
        if let Some(bindings) = &mut self.physical {
            bindings
                .instances
                .push(scope.physical_binding(instance.name()));
        }
        self.instance(
            module,
            Placement {
                parent: Some(scope.instance),
                path,
                name,
                origin,
                params,
                connections,
            },
        )
    }
}
