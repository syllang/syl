use super::*;
use crate::hir::{resolve::HirResolution, view::HirDesignViewExt};
use syl_hir::{FormatPart, FormatSpec, HirDefKind};

fn invalid(message: impl Into<String>, span: Span) -> CompileError {
    CompileError::lowering_at(
        EirError::InvalidFormat {
            message: message.into(),
        },
        span,
    )
}

impl TypePhaseChecker {
    pub(super) fn check_clocked_message(
        &mut self,
        expr: &HirBodyExpr,
        kind: BuiltinIntrinsic,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let HirExprNode::Call { args, .. } = &expr.node else {
            return Ok(());
        };
        let owner = self.current_owner()?;
        let mut names = std::collections::BTreeSet::new();
        let mut positional = Vec::new();
        for arg in args {
            let Some(name) = arg.name.as_deref() else {
                positional.push(arg);
                continue;
            };
            if !names.insert(name) {
                errors.push(invalid(format!("duplicate argument '{name}'"), arg.span()));
            }
            self.check_hardware_value_expr(&arg.value, errors)?;
            let ty = self.infer_expr_type(owner, &arg.value);
            let valid = match name {
                "clk" => matches!(ty, TirType::Clock { .. }),
                "rst" => matches!(ty, TirType::Reset { .. }),
                "when" if kind == BuiltinIntrinsic::Log => ty == TirType::Bit,
                _ => {
                    errors.push(invalid(format!("unknown argument '{name}'"), arg.span()));
                    continue;
                }
            };
            if !valid {
                errors.push(invalid(
                    format!(
                        "'{name}' requires a {} expression",
                        match name {
                            "clk" => "Clock",
                            "rst" => "Reset",
                            _ => "Bit",
                        }
                    ),
                    arg.value.span(),
                ));
            }
        }
        let mut positional = positional.as_slice();
        if kind == BuiltinIntrinsic::Assert {
            let Some((cond, rest)) = positional.split_first() else {
                return Err(CompileError::lowering_at(
                    EirError::AssertionRequiresSingleCondition,
                    expr.span(),
                ));
            };
            self.check_hardware_value_expr(&cond.value, errors)?;
            if self.infer_expr_type(owner, &cond.value) != TirType::Bit {
                errors.push(CompileError::lowering_at(
                    EirError::AssertionConditionMustBeBit,
                    cond.value.span(),
                ));
            }
            positional = rest;
            if positional.is_empty() {
                return Ok(());
            }
        }
        let Some((message, values)) = positional.split_first() else {
            return Err(invalid("expected a format string literal", expr.span()));
        };
        let Some(template) = &message.format else {
            return Err(invalid("expected a format string literal", message.span()));
        };
        let parts = template.as_ref().map_err(|e| invalid(&e.message, e.span))?;
        let mut used = vec![false; values.len()];
        for part in parts {
            let (value, spec) = match part {
                FormatPart::Literal(_) => continue,
                FormatPart::Capture { expr, spec } => (expr, spec),
                FormatPart::Argument { index, spec } => {
                    let Some(arg) = values.get(*index) else {
                        errors.push(invalid(
                            format!("format argument {index} is missing"),
                            message.span(),
                        ));
                        continue;
                    };
                    used[*index] = true;
                    (&arg.value, spec)
                }
            };
            let ty = self.infer_expr_type(owner, value);
            let software = match &ty {
                TirType::Bool => true,
                TirType::Named {
                    kind: Some(HirDefKind::Struct),
                    ..
                } => self.is_software_struct(value),
                _ => false,
            };
            if software {
                self.check_format_const_expr(value, errors)?;
            } else {
                self.check_hardware_value_expr(value, errors)?;
                if ty != TirType::Nat {
                    Self::record_recoverable(
                        errors,
                        self.check_packed_format(&ty, *spec, value.span(), 0),
                    );
                }
            }
        }
        for (arg, used) in values.iter().zip(used) {
            if !used {
                errors.push(invalid("unused positional format argument", arg.span()));
            }
        }
        Ok(())
    }

    // A hardware port specialized to a software struct is still a port.
    // Only elaboration values can take the software struct formatting path.
    fn is_software_struct(&self, value: &HirBodyExpr) -> bool {
        match &value.node {
            HirExprNode::Group(base) | HirExprNode::Field { base, .. } => {
                self.is_software_struct(base)
            }
            HirExprNode::Ident(_) => {
                self.current_owner()
                    .ok()
                    .and_then(|owner| self.hir.expr_resolution(owner, value).ok().flatten())
                    .is_some_and(|resolution| match resolution {
                        HirResolution::Def(id) => self.hir.consts().contains_key(&id),
                        HirResolution::Local(id) => self.hir.local(id).is_some_and(|l| {
                            matches!(l.kind, HirLocalKind::Const | HirLocalKind::Var)
                        }),
                        _ => false,
                    })
            }
            HirExprNode::Match { arms, .. } => {
                arms.iter().all(|arm| self.is_software_struct(&arm.value))
            }
            HirExprNode::Aggregate { .. } | HirExprNode::Call { .. } => true,
            _ => false,
        }
    }

    // Generic cells use a packed port and a width parameter. Explicit numeric
    // formats have the same meaning for every specialization. Default/debug
    // require the signedness, enum names or bundle structure of a known type.
    fn check_packed_format(
        &self,
        ty: &TirType,
        spec: FormatSpec,
        span: Span,
        depth: usize,
    ) -> Result<(), CompileError> {
        let unsupported = || invalid(format!("cannot format value of type {}", ty.label()), span);
        match ty {
            TirType::Bit | TirType::UInt { .. } | TirType::Bits { .. } | TirType::SInt { .. }
                if self.hardware_width(ty) != Some(0) =>
            {
                Ok(())
            }
            TirType::Named {
                kind: Some(HirDefKind::Enum),
                ..
            } => Ok(()),
            TirType::Named {
                generic: Some(id),
                name,
                ..
            } if self
                .hir
                .local(*id)
                .is_some_and(|l| self.generic_kind(l.owner, name) == Some("type")) =>
            {
                if !matches!(
                    spec,
                    FormatSpec::Hex { .. }
                        | FormatSpec::Binary { .. }
                        | FormatSpec::Signed
                        | FormatSpec::Unsigned
                ) {
                    return Err(invalid(
                        format!(
                            "cannot format generic type {name} without an explicit bit format such as :#x, :b, :u or :s"
                        ),
                        span,
                    ));
                }
                Ok(())
            }
            TirType::Named {
                kind: Some(HirDefKind::Bundle),
                def: Some(def),
                ..
            } if depth < super::super::cycles::MAX_TYPE_EXPANSION_DEPTH => {
                let bundle = self.hir.bundles().get(def).ok_or_else(unsupported)?;
                if bundle.fields.is_empty() {
                    return Err(unsupported());
                }
                for field in &bundle.fields {
                    let field_ty = self
                        .field_type_for(ty, &field.name)
                        .ok_or_else(unsupported)?;
                    self.check_packed_format(&field_ty, spec, span, depth + 1)?;
                }
                Ok(())
            }
            _ => Err(unsupported()),
        }
    }
}
