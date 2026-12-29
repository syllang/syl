use super::{
    Builder, HardwareError, HwDirection, HwItem, HwOrigin, Placement, Result, Scope, reset,
    specialization,
};
use crate::hardware::{
    EdgeKind, Role, SignalKind,
    graph::{Edge, Endpoint, Site},
};
use syl_hw::{FormatPiece, HwExpr, HwInstance};

#[derive(Clone, Copy)]
struct Drive {
    target: Option<Endpoint>,
    kind: EdgeKind,
    site: usize,
}

impl<'hw> Builder<'_, 'hw> {
    fn site(&mut self, scope: &Scope<'_>, origin: &HwOrigin) -> Result<usize> {
        let name = scope.binding("", origin);
        self.expansions(scope, origin, &name)?;
        let id = self.graph.sites.len();
        self.graph.sites.push(Site {
            source: self.location(origin),
            expansions: name.expansions,
        });
        Ok(id)
    }

    fn link(
        &mut self,
        drive: Drive,
        from: Option<Endpoint>,
        role: Role,
        aligned: bool,
    ) -> Result<()> {
        self.graph.connect(Edge {
            from,
            to: drive.target,
            kind: drive.kind,
            role,
            site: drive.site,
            aligned,
        })
    }

    fn read(&mut self, scope: &Scope<'_>, drive: Drive, value: &HwExpr, role: Role) -> Result<()> {
        let reads = self.reads(scope, value, role)?;
        if reads.is_empty() && role == Role::Data {
            // Constant assignments have a drive site even without an input.
            self.link(drive, None, role, false)?;
        }
        for read in reads {
            self.link(drive, Some(read.endpoint), read.role, read.aligned)?;
        }
        Ok(())
    }

    fn drive(
        &mut self,
        scope: &Scope<'_>,
        target: &HwExpr,
        kind: EdgeKind,
        site: usize,
    ) -> Result<Drive> {
        let (target, addresses) = self.target(scope, target)?;
        let drive = Drive {
            target: Some(target),
            kind,
            site,
        };
        for read in addresses {
            self.link(drive, Some(read.endpoint), read.role, false)?;
        }
        Ok(drive)
    }

    fn control(&self, scope: &Scope<'_>, expr: &HwExpr) -> Result<usize> {
        if let HwExpr::Ident(name) = expr {
            return scope.resolve(name);
        }
        Err(HardwareError::InvalidDesign(format!(
            "unresolved clock or reset expression in `{}`",
            scope.instance
        )))
    }

    fn clock(&mut self, scope: &Scope<'_>, drive: Drive, expr: &HwExpr) -> Result<()> {
        let node = self.control(scope, expr)?;
        if let Some(target) = drive.target {
            self.graph.nodes[target.node].clock = Some(node);
        }
        self.link(drive, Some(self.graph.whole(node)), Role::Clock, false)
    }

    fn alias(&mut self, drive: Drive, source: usize) {
        let Some(target) = drive.target else { return };
        let node = &self.graph.nodes[target.node];
        let source_signal = &self.graph.nodes[source].signal;
        let same_control = (node.signal.is_clock && source_signal.is_clock)
            || (node.signal.reset.is_some()
                && source_signal.reset.is_some()
                && source_signal.kind != SignalKind::Register);
        if same_control && target == self.graph.whole(target.node) {
            self.graph.nodes[target.node].alias = Some(source);
        }
    }

    pub(super) fn core(
        &mut self,
        scope: &Scope<'hw>,
        item: &HwItem,
        origin: &HwOrigin,
    ) -> Result<()> {
        if matches!(
            item,
            HwItem::StaticParam { .. }
                | HwItem::SignalDecl { .. }
                | HwItem::ControlSignalDecl { .. }
                | HwItem::StorageDecl { .. }
        ) {
            return Ok(());
        }
        let site = self.site(scope, origin)?;
        match item {
            HwItem::ContinuousDrive { lhs, rhs } => {
                let drive = self.drive(scope, lhs, EdgeKind::Continuous, site)?;
                if let HwExpr::Ident(source) = rhs
                    && let Some(&id) = scope.names.get(source)
                {
                    self.alias(drive, id);
                }
                self.read(scope, drive, rhs, Role::Data)?;
            }
            HwItem::ClockedStorage {
                clock,
                target,
                reset: config,
                next,
            } => {
                let drive = self.drive(scope, target, EdgeKind::Register, site)?;
                self.clock(scope, drive, clock)?;
                if let Some(config) = config {
                    let id = self.control(scope, config.condition())?;
                    let reset = reset(self.graph.name(id), config.mode(), config.polarity())?;
                    let node = &mut self.graph.nodes[drive.target.expect("register target").node];
                    node.reset = Some(id);
                    node.signal.reset = Some(reset);
                    self.link(drive, Some(self.graph.whole(id)), Role::Reset, false)?;
                    self.read(scope, drive, config.value(), Role::ResetValue)?;
                }
                self.read(scope, drive, next, Role::Data)?;
            }
            HwItem::MemoryDecl {
                name,
                init,
                init_file,
                ..
            } => {
                if !init.is_empty() || init_file.is_some() {
                    let target = self.graph.whole(scope.resolve(name)?);
                    let depth = self.graph.nodes[target.node].signal.depth;
                    if !init.is_empty() && depth.map(|n| n as usize) != Some(init.len()) {
                        return Err(HardwareError::InvalidDesign(format!(
                            "initializer length must equal memory depth in `{}.{name}`",
                            scope.instance
                        )));
                    }
                    // Record the declared origin without opening files or simulating the contents.
                    let drive = Drive {
                        target: Some(target),
                        kind: EdgeKind::MemoryInit,
                        site,
                    };
                    self.link(drive, None, Role::Data, false)?;
                }
            }
            HwItem::MemoryWrite {
                mask,
                clock,
                memory,
                enable,
                addr,
                data,
            } => {
                let drive = Drive {
                    target: Some(self.graph.whole(scope.resolve(memory)?)),
                    kind: EdgeKind::MemoryWrite,
                    site,
                };
                self.clock(scope, drive, clock)?;
                self.read(scope, drive, enable, Role::Enable)?;
                self.read(scope, drive, addr, Role::Address)?;
                self.read(scope, drive, data, Role::Data)?;
                if let Some((value, lanes, _)) = mask {
                    let width = self.graph.nodes[scope.resolve(memory)?].signal.width;
                    let lanes = specialization::dimension(lanes, &scope.params)
                        .map_err(HardwareError::InvalidDesign)?;
                    if !width.is_multiple_of(lanes) {
                        return Err(HardwareError::InvalidDesign(format!(
                            "invalid write mask lane count in `{}.{memory}`",
                            scope.instance
                        )));
                    }
                    self.read(scope, drive, value, Role::Mask)?;
                }
            }
            HwItem::MemorySyncRead {
                clock,
                memory,
                enable,
                addr,
                target,
            } => {
                let drive = self.drive(scope, target, EdgeKind::MemoryRead, site)?;
                self.clock(scope, drive, clock)?;
                self.read(scope, drive, enable, Role::Enable)?;
                self.read(scope, drive, addr, Role::Address)?;
                self.link(
                    drive,
                    Some(self.graph.whole(scope.resolve(memory)?)),
                    Role::Data,
                    false,
                )?;
            }
            HwItem::ClockedAssert {
                clock,
                trigger,
                message,
            }
            | HwItem::ClockedLog {
                clock,
                trigger,
                message,
            } => {
                let kind = if matches!(item, HwItem::ClockedAssert { .. }) {
                    EdgeKind::Assertion
                } else {
                    EdgeKind::Log
                };
                let drive = Drive {
                    target: None,
                    kind,
                    site,
                };
                self.clock(scope, drive, clock)?;
                self.read(scope, drive, trigger, Role::Condition)?;
                for piece in message {
                    if let FormatPiece::Value { expr, .. } = piece {
                        self.read(scope, drive, expr, Role::Message)?;
                    }
                }
            }
            HwItem::Instance(instance) => self.instance(scope, instance, origin, site)?,
            HwItem::InitialError { message } => {
                let detail = match message {
                    HwExpr::Str(text) => text.as_str(),
                    _ => "active compile-time error",
                };
                return Err(HardwareError::InvalidDesign(format!(
                    "{}: {detail}",
                    scope.instance
                )));
            }
            _ => {
                return Err(HardwareError::InvalidDesign(format!(
                    "unsupported hardware item in `{}`",
                    scope.instance
                )));
            }
        }
        Ok(())
    }

    fn instance(
        &mut self,
        scope: &Scope<'hw>,
        instance: &HwInstance,
        origin: &HwOrigin,
        site: usize,
    ) -> Result<()> {
        let module = self.selection.target(instance)?;
        let name = match origin.source_field() {
            Some(binding) => scope.binding(binding, origin),
            None => scope.source(instance.source_name(), origin),
        };
        let parent = self.expansions(scope, origin, &name)?;
        let args = specialization::instance_parameters(module, instance, &scope.params, &name.path)
            .map_err(HardwareError::InvalidDesign)?;
        let child = self.module(
            module,
            name.path,
            &args,
            Some(Placement {
                parent,
                origin,
                ancestors: scope.ancestors.clone(),
            }),
        )?;
        for connection in instance.connections() {
            let formal = child.resolve(connection.formal())?;
            let actual = connection.actual();
            let direction = module
                .ports()
                .iter()
                .find(|p| p.name() == connection.formal())
                .ok_or_else(|| {
                    HardwareError::InvalidDesign(format!(
                        "unknown port `{}.{}`",
                        child.instance,
                        connection.formal()
                    ))
                })?
                .direction();
            let kind = if direction == HwDirection::InOut {
                EdgeKind::Inout
            } else {
                EdgeKind::Connection
            };
            if direction != HwDirection::Out {
                let drive = Drive {
                    target: Some(self.graph.whole(formal)),
                    kind,
                    site,
                };
                if let HwExpr::Ident(source) = actual
                    && let Some(&id) = scope.names.get(source)
                {
                    self.alias(drive, id);
                }
                self.read(scope, drive, actual, Role::Data)?;
            }
            if direction != HwDirection::In {
                let drive = self.drive(scope, actual, kind, site)?;
                self.alias(drive, formal);
                self.link(drive, Some(self.graph.whole(formal)), Role::Data, true)?;
            }
        }
        if !module.is_extern() {
            self.pending.push(child);
        }
        Ok(())
    }

    pub(super) fn external(&mut self, scope: &Scope<'_>) -> Result<()> {
        // The interface establishes direction. No dependency or timing path
        // through a missing implementation is inferred from its pin list.
        for port in scope.module.ports() {
            let signal = self.graph.whole(scope.resolve(port.name())?);
            let site = self.site(scope, port.origin().ok_or(HardwareError::Unavailable)?)?;
            let mut drive = Drive {
                target: None,
                kind: EdgeKind::Extern,
                site,
            };
            if port.direction() != HwDirection::Out {
                self.link(drive, Some(signal), Role::Data, false)?;
            }
            if port.direction() != HwDirection::In {
                drive.target = Some(signal);
                self.link(drive, None, Role::Data, false)?;
            }
        }
        Ok(())
    }
}
