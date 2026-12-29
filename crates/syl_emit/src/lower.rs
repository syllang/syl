use super::{CompileError, sv_ir::*};
use syl_hw::{
    HwBinaryOp, HwConnection, HwDirection, HwExpr, HwInstance, HwItem, HwParam, HwParamBind,
    HwPort, HwReset, HwSelectArm, HwSelectMode, HwUnaryOp, ParametricHwItem, ParametricHwModule,
};

#[non_exhaustive]
pub(super) struct SvEmitter<'a> {
    source_comments: bool,
    lookup: Option<&'a dyn crate::SourceLocationLookup>,
}

impl<'a> SvEmitter<'a> {
    pub(super) fn new(
        source_comments: bool,
        lookup: Option<&'a dyn crate::SourceLocationLookup>,
    ) -> Self {
        Self {
            source_comments,
            lookup,
        }
    }

    pub(super) fn lower<'m>(
        &self,
        input: impl Iterator<Item = &'m ParametricHwModule>,
    ) -> Result<SvDesign, CompileError> {
        let input: Vec<_> = input.collect();
        let outputs = super::inout::output_ports(&input);
        let mut modules = Vec::new();
        for module in input.into_iter().filter(|m| !m.is_extern()) {
            modules.push(self.lower_module(module, &outputs)?);
        }
        Ok(SvDesign::new(modules))
    }

    fn lower_module(
        &self,
        module: &ParametricHwModule,
        outputs: &super::inout::Outputs,
    ) -> Result<SvModule, CompileError> {
        let params = module
            .params()
            .iter()
            .map(|param| self.lower_param(param))
            .collect::<Result<Vec<_>, _>>()?;
        let ports = module
            .ports()
            .iter()
            .map(|port| self.lower_port(port))
            .collect::<Result<Vec<_>, _>>()?;
        let mut items = self.lower_items(module.items())?;
        super::inout::decode(&mut items, &ports, &params, outputs);
        super::temporaries::prepare(&mut items, &ports);
        let mut comments = Vec::new();
        if self.source_comments {
            let path = module.canonical_path().join(".");
            if !path.is_empty() && path != module.name() {
                comments.push(format!("syl: {}", path.replace(['\n', '\r'], " ")));
            }
            if let Some(origin) = module.origin() {
                comments.push(self.source(origin));
            }
        }
        comments.extend(module.doc().map(str::to_owned));
        let doc = (!comments.is_empty()).then(|| comments.join("\n"));
        let mut sv = SvModule::new(module.name(), params, ports, items).with_doc(doc);
        sv.canonical_path = module.canonical_path().to_vec();
        if let Some(origin) = module.origin() {
            sv.attrs = origin.sv_attrs().to_vec();
        }
        Ok(sv)
    }

    fn lower_param(&self, param: &HwParam) -> Result<SvParam, CompileError> {
        let default = match param.default_expr() {
            Some(expr) => {
                let text = printer::parameter_expression(&self.lower_expr(expr)?);
                if matches!(expr, HwExpr::Str(_)) {
                    SvParamDefault::String(text)
                } else if param.is_bool()
                    || matches!(expr, HwExpr::Int(_) | HwExpr::Ident(_) | HwExpr::Bool(_))
                {
                    SvParamDefault::Text(text)
                } else {
                    SvParamDefault::ComputedNat(text)
                }
            }
            None if param.default() == "\"\"" => SvParamDefault::String(param.default().into()),
            None => SvParamDefault::Text(Self::normalize_param_value(param.default())),
        };
        Ok(SvParam::new(param.name(), default).with_doc(param.doc().map(ToOwned::to_owned)))
    }

    fn lower_port(&self, port: &HwPort) -> Result<SvPort, CompileError> {
        Ok(SvPort::new(
            self.lower_direction(port.direction())?,
            port.width(),
            port.name(),
        )
        .with_doc(port.doc().map(ToOwned::to_owned)))
    }

    fn lower_direction(&self, direction: HwDirection) -> Result<SvDirection, CompileError> {
        match direction {
            HwDirection::In => Ok(SvDirection::Input),
            HwDirection::InOut => Ok(SvDirection::InOut),
            HwDirection::Out => Ok(SvDirection::Output),
            _ => Err(CompileError::unsupported_hwir("unknown port direction")),
        }
    }

    fn lower_item(&self, item: &ParametricHwItem) -> Result<SvItem, CompileError> {
        match item {
            ParametricHwItem::Core { item, .. } => self.lower_core_item(item),
            ParametricHwItem::StaticIf {
                cond,
                label,
                then_items,
                else_items,
                ..
            } => Ok(SvItem::GenerateIf {
                cond: self.lower_expr(cond)?,
                label: label.clone(),
                then_items: self.lower_items(then_items)?,
                else_items: self.lower_items(else_items)?,
            }),
            ParametricHwItem::StaticFor {
                index,
                start,
                end,
                label,
                items,
                ..
            } => Ok(SvItem::GenerateFor {
                genvar: index.clone(),
                start: self.lower_expr(start)?,
                end: self.lower_expr(end)?,
                label: label.clone(),
                items: self.lower_items(items)?,
            }),
            _ => Err(CompileError::unsupported_hwir(
                "unknown parametric HWIR item",
            )),
        }
    }

    fn lower_core_item(&self, item: &HwItem) -> Result<SvItem, CompileError> {
        match item {
            HwItem::MemoryDecl {
                init,
                init_file,
                name,
                elem_width,
                depth,
            } => Ok(SvItem::MemoryDecl {
                init: init.clone(),
                init_file: init_file.clone(),
                name: name.clone(),
                elem_width: elem_width.clone(),
                depth: depth.clone(),
            }),
            HwItem::MemoryWrite {
                mask,
                clock,
                memory,
                enable,
                addr,
                data,
            } => Ok(SvItem::MemoryWrite {
                mask: mask
                    .as_ref()
                    .map(|(m, n, w)| self.lower_expr(m).map(|m| (m, n.clone(), w.clone())))
                    .transpose()?,
                clock: self.lower_expr(clock)?,
                memory: memory.clone(),
                enable: self.lower_expr(enable)?,
                addr: self.lower_expr(addr)?,
                data: self.lower_expr(data)?,
            }),
            HwItem::MemorySyncRead {
                clock,
                memory,
                enable,
                addr,
                target,
            } => Ok(SvItem::MemorySyncRead {
                clock: self.lower_expr(clock)?,
                memory: memory.clone(),
                enable: self.lower_expr(enable)?,
                addr: self.lower_expr(addr)?,
                target: self.lower_expr(target)?,
            }),
            HwItem::StaticParam { name, value } => Ok(SvItem::LocalParam {
                name: name.clone(),
                value: self.lower_expr(value)?,
            }),
            HwItem::SignalDecl { width, name } | HwItem::ControlSignalDecl { width, name, .. } => {
                Ok(SvItem::Wire {
                    width: width.clone(),
                    name: name.clone(),
                    kind: SvWireKind::Plain,
                })
            }
            HwItem::StorageDecl { width, name } => Ok(SvItem::Reg {
                width: width.clone(),
                name: name.clone(),
            }),
            HwItem::ContinuousDrive { lhs, rhs } => Ok(SvItem::Assign {
                lhs: self.lower_expr(lhs)?,
                rhs: self.lower_expr(rhs)?,
            }),
            HwItem::ClockedStorage {
                clock,
                target,
                reset,
                next,
            } => Ok(SvItem::AlwaysReg {
                clock: self.lower_expr(clock)?,
                target: self.lower_expr(target)?,
                reset: reset
                    .as_ref()
                    .map(|reset| self.lower_reset(reset))
                    .transpose()?,
                next: self.lower_expr(next)?,
            }),
            HwItem::Instance(instance) => Ok(SvItem::Instance(self.lower_instance(instance)?)),
            HwItem::InitialError { message } => Ok(SvItem::InitialError {
                message: self.lower_expr(message)?,
            }),
            _ => Err(CompileError::unsupported_hwir("unknown HWIR item")),
        }
    }

    fn lower_items(&self, items: &[ParametricHwItem]) -> Result<Vec<SvItem>, CompileError> {
        let mut out = Vec::new();
        let mut last = None;
        let mut groups = Vec::<(SvExpr, usize)>::new();
        for item in items {
            if let ParametricHwItem::Core { item: core, .. } = item
                && let HwItem::ClockedAssert {
                    clock,
                    trigger,
                    message,
                }
                | HwItem::ClockedLog {
                    clock,
                    trigger,
                    message,
                } = core
            {
                let clock = self.lower_expr(clock)?;
                let index = match groups.iter().find(|(domain, _)| *domain == clock) {
                    Some((_, index)) => *index,
                    None => {
                        let index = out.len();
                        groups.push((clock.clone(), index));
                        out.push(SvItem::ClockedMessages {
                            clock,
                            logs: vec![],
                            assertions: vec![],
                        });
                        index
                    }
                };
                let SvItem::ClockedMessages {
                    logs, assertions, ..
                } = &mut out[index]
                else {
                    unreachable!("index of clock group")
                };
                let entries = if matches!(core, HwItem::ClockedLog { .. }) {
                    logs
                } else {
                    assertions
                };
                entries.push(SvMessage {
                    source: self.source_comments.then(|| self.source(item.origin())),
                    trigger: self.lower_expr(trigger)?,
                    pieces: message
                        .iter()
                        .map(|piece| {
                            piece.try_map(|expr| self.lower_expr(expr), |width| Ok(width.clone()))
                        })
                        .collect::<Result<_, _>>()?,
                });
                continue;
            }
            let lowered = self.lower_item(item)?;
            if self.source_comments
                && !matches!(
                    lowered,
                    SvItem::Wire { .. } | SvItem::Reg { .. } | SvItem::LocalParam { .. }
                )
            {
                let comment = self.source(item.origin());
                if last.as_ref() != Some(&comment) {
                    out.push(SvItem::Source(comment.clone()));
                }
                last = Some(comment);
            }
            if !item.origin().sv_attrs().is_empty() {
                out.push(SvItem::Attributes(item.origin().sv_attrs().to_vec()));
            }
            out.push(lowered);
        }
        Ok(out)
    }

    fn source(&self, origin: &syl_hw::HwOrigin) -> String {
        let location = self
            .lookup
            .and_then(|lookup| lookup.lookup(origin.source_index(), origin.span_start()));
        let mut comment = match location {
            Some(loc) => format!("source: {}:{}", loc.file(), loc.line()),
            None => format!(
                "source: source#{}:{}..{}",
                origin.source_index(),
                origin.span_start(),
                origin.span_end()
            ),
        };
        for frame in origin.expansion_stack() {
            comment.push_str(&format!(" (via {}:{})", frame.callable(), frame.instance()));
        }
        comment.replace(['\n', '\r'], " ")
    }

    fn lower_reset(&self, reset: &HwReset) -> Result<SvReset, CompileError> {
        let mut lowered = SvReset::new(
            self.lower_expr(reset.condition())?,
            self.lower_expr(reset.value())?,
        );
        lowered.mode = match reset.mode() {
            syl_hw::HwResetMode::Sync => SvResetMode::Sync,
            syl_hw::HwResetMode::Async => SvResetMode::Async,
            _ => return Err(CompileError::unsupported_hwir("unknown reset mode")),
        };
        lowered.polarity = match reset.polarity() {
            syl_hw::HwResetPolarity::ActiveHigh => SvResetPolarity::ActiveHigh,
            syl_hw::HwResetPolarity::ActiveLow => SvResetPolarity::ActiveLow,
            _ => return Err(CompileError::unsupported_hwir("unknown reset polarity")),
        };
        Ok(lowered)
    }

    fn lower_instance(&self, instance: &HwInstance) -> Result<SvInstance, CompileError> {
        Ok(SvInstance::new(
            instance.module(),
            instance
                .params()
                .iter()
                .map(|param| self.lower_param_bind(param))
                .collect(),
            instance.name(),
            instance
                .connections()
                .iter()
                .map(|conn| self.lower_connection(conn))
                .collect::<Result<Vec<_>, _>>()?,
            instance.open_outputs().to_vec(),
        ))
    }

    fn lower_param_bind(&self, param: &HwParamBind) -> SvParamBind {
        SvParamBind::new(param.name(), Self::normalize_param_value(param.value()))
    }

    fn normalize_param_value(value: &str) -> String {
        match value.trim() {
            "true" => "1'b1".to_string(),
            "false" => "1'b0".to_string(),
            text => text
                .parse::<u64>()
                .map(printer::decimal_literal)
                .unwrap_or_else(|_| value.to_owned()),
        }
    }

    fn lower_connection(&self, conn: &HwConnection) -> Result<SvConnection, CompileError> {
        Ok(SvConnection::new(
            conn.formal(),
            self.lower_expr(conn.actual())?,
        ))
    }

    fn lower_select_arm(&self, arm: &HwSelectArm) -> Result<SvSelectArm, CompileError> {
        Ok(SvSelectArm::new(
            self.lower_expr(arm.guard())?,
            self.lower_expr(arm.value())?,
        ))
    }

    fn lower_select_mode(&self, mode: HwSelectMode) -> SvSelectMode {
        if mode.is_unique() {
            SvSelectMode::Unique
        } else {
            SvSelectMode::Priority
        }
    }

    fn lower_expr(&self, expr: &HwExpr) -> Result<SvExpr, CompileError> {
        match expr {
            HwExpr::Ident(name) => Ok(SvExpr::Ident(name.clone())),
            HwExpr::Int(value) => Ok(SvExpr::Int(*value)),
            HwExpr::Bool(value) => Ok(SvExpr::Bool(*value)),
            HwExpr::Str(value) => Ok(SvExpr::Str(value.clone())),
            HwExpr::HighZ => Ok(SvExpr::HighZ),
            HwExpr::Zero => Ok(SvExpr::Zero),
            HwExpr::Unary { op, expr } => Ok(SvExpr::Unary {
                op: self.lower_unary_op(*op)?,
                expr: Box::new(self.lower_expr(expr)?),
            }),
            HwExpr::Binary { op, left, right } => {
                let mut left = self.lower_expr(left)?;
                let mut right = self.lower_expr(right)?;
                // Negative match constants are signed unsized decimals. Without
                // the cast, SV zero-extends a narrow packed SInt scrutinee.
                if *op==HwBinaryOp::Eq && [&left,&right].iter().any(|operand|matches!(operand,SvExpr::Unary {op:SvUnaryOp::Neg,expr} if matches!(expr.as_ref(),SvExpr::Int(_)))) {
                    let signed=|arg|SvExpr::Call{name:"$signed".into(),args:vec![arg]};
                    left=signed(left);
                    right=signed(right);
                }
                Ok(SvExpr::Binary {
                    op: self.lower_binary_op(*op)?,
                    left: Box::new(left),
                    right: Box::new(right),
                })
            }
            HwExpr::Mux {
                cond,
                then_value,
                else_value,
            } => Ok(SvExpr::Mux {
                cond: Box::new(self.lower_expr(cond)?),
                then_value: Box::new(self.lower_expr(then_value)?),
                else_value: Box::new(self.lower_expr(else_value)?),
            }),
            HwExpr::Select {
                mode,
                arms,
                default,
            } => Ok(SvExpr::Select {
                mode: self.lower_select_mode(*mode),
                arms: arms
                    .iter()
                    .map(|arm| self.lower_select_arm(arm))
                    .collect::<Result<Vec<_>, _>>()?,
                default: Box::new(self.lower_expr(default)?),
            }),
            HwExpr::Concat(parts) => Ok(SvExpr::Concat(
                parts
                    .iter()
                    .map(|part| self.lower_expr(part))
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            HwExpr::Slice { value, high, low } => Ok(SvExpr::Slice {
                value: Box::new(self.lower_expr(value)?),
                high: high.clone(),
                low: low.clone(),
            }),
            HwExpr::IndexedPartSelect {
                value,
                index,
                width,
            } => Ok(SvExpr::IndexedPartSelect {
                value: Box::new(self.lower_expr(value)?),
                index: Box::new(self.lower_expr(index)?),
                width: width.clone(),
            }),
            HwExpr::Index { value, index } => Ok(SvExpr::Index {
                value: Box::new(self.lower_expr(value)?),
                index: Box::new(self.lower_expr(index)?),
            }),
            HwExpr::Call { name, args } => Ok(SvExpr::Call {
                name: self.lower_call_name(name),
                args: args
                    .iter()
                    .map(|arg| self.lower_expr(arg))
                    .collect::<Result<Vec<_>, _>>()?,
            }),
            _ => Err(CompileError::unsupported_hwir("unknown HWIR expression")),
        }
    }

    fn lower_call_name(&self, name: &str) -> String {
        match name {
            "clog2" => "$clog2".to_string(),
            _ => name.to_string(),
        }
    }

    fn lower_unary_op(&self, op: HwUnaryOp) -> Result<SvUnaryOp, CompileError> {
        match op {
            HwUnaryOp::Neg => Ok(SvUnaryOp::Neg),
            HwUnaryOp::Not => Ok(SvUnaryOp::Not),
            HwUnaryOp::BitNot => Ok(SvUnaryOp::BitNot),
            HwUnaryOp::Signed => Ok(SvUnaryOp::Signed),
            HwUnaryOp::Unsigned => Ok(SvUnaryOp::Unsigned),
            _ => Err(CompileError::unsupported_hwir("unknown unary operator")),
        }
    }

    fn lower_binary_op(&self, op: HwBinaryOp) -> Result<SvBinaryOp, CompileError> {
        match op {
            HwBinaryOp::OrOr => Ok(SvBinaryOp::OrOr),
            HwBinaryOp::AndAnd => Ok(SvBinaryOp::AndAnd),
            HwBinaryOp::Eq => Ok(SvBinaryOp::Eq),
            HwBinaryOp::NotEq => Ok(SvBinaryOp::NotEq),
            HwBinaryOp::Lt => Ok(SvBinaryOp::Lt),
            HwBinaryOp::LtEq => Ok(SvBinaryOp::LtEq),
            HwBinaryOp::Gt => Ok(SvBinaryOp::Gt),
            HwBinaryOp::GtEq => Ok(SvBinaryOp::GtEq),
            HwBinaryOp::Add => Ok(SvBinaryOp::Add),
            HwBinaryOp::Sub => Ok(SvBinaryOp::Sub),
            HwBinaryOp::Mul => Ok(SvBinaryOp::Mul),
            HwBinaryOp::Div => Ok(SvBinaryOp::Div),
            HwBinaryOp::Rem => Ok(SvBinaryOp::Rem),
            HwBinaryOp::Shl => Ok(SvBinaryOp::Shl),
            HwBinaryOp::Shr => Ok(SvBinaryOp::Shr),
            HwBinaryOp::AShr => Ok(SvBinaryOp::AShr),
            HwBinaryOp::BitAnd => Ok(SvBinaryOp::BitAnd),
            HwBinaryOp::BitOr => Ok(SvBinaryOp::BitOr),
            HwBinaryOp::BitXor => Ok(SvBinaryOp::BitXor),
            _ => Err(CompileError::unsupported_hwir("unknown binary operator")),
        }
    }
}

#[cfg(test)]
mod tests;
