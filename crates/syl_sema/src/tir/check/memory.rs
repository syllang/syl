use super::super::{BuiltinIntrinsic, BuiltinResolver, TirType, TypePhaseChecker};
use crate::{CompileError, EirError, TirError, hir::view::HirDesignViewExt};
use syl_hir::{HirBodyExpr, HirExprNode, HirLocalKind, HirStmt, resolution::HirResolution};

impl TypePhaseChecker {
    pub(super) fn memory_builtin(&self, expr: &HirBodyExpr) -> Option<BuiltinIntrinsic> {
        let HirExprNode::Call { callee, .. } = &expr.node else {
            return None;
        };
        BuiltinResolver::new(&self.hir, self.current_owner)
            .resolve_call_callee(callee)
            .filter(|b| {
                matches!(
                    b,
                    BuiltinIntrinsic::MemWrite | BuiltinIntrinsic::MemReadSync
                )
            })
    }

    pub(super) fn check_memory_decl(
        &mut self,
        stmt: &HirStmt,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let HirStmt::Mem {
            id,
            name,
            ty,
            span,
            attrs,
            init,
        } = stmt
        else {
            return Ok(());
        };
        self.record_decl_local_binding(name, *id, *span, super::BindingKind::Local)?;
        let ty = self.type_from_mir_type_ref(self.current_owner()?, ty)?;
        if !matches!(ty, TirType::Array { .. }) {
            errors.push(CompileError::lowering_at(
                EirError::MemoryRequiresArrayType,
                *span,
            ));
        }
        if let Some(words) = init
            && let TirType::Array { len, elem } = &ty
        {
            if self.term_value(len) != Some(words.len() as u64)
                || words.is_empty()
                || attrs.iter().any(|a| a.name == "mem_init_file")
            {
                errors.push(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: format!("a single initializer of {len} words"),
                        actual: format!("{} words", words.len()),
                    },
                    *span,
                ));
            }
            for e in words {
                let (magnitude, negative) = match (&**elem, &e.node) {
                    (
                        TirType::SInt { .. },
                        HirExprNode::Unary {
                            op: syl_syntax::UnaryOp::Neg,
                            expr,
                        },
                    ) => (expr.as_ref(), true),
                    _ => (e, false),
                };
                let n = match &magnitude.node {
                    HirExprNode::Int(n) => Some(*n),
                    _ => self
                        .nat_value(self.current_owner()?, magnitude)
                        .map(u128::from),
                };
                let valid = n.is_some_and(|n| {
                    self.packed_width(elem).is_none_or(|w| {
                        if negative {
                            (1..=128).contains(&w) && n <= (1u128 << (w - 1))
                        } else {
                            w >= 128 || n < (1u128 << w)
                        }
                    })
                });
                if !valid {
                    errors.push(CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: format!("constant word fitting {}", elem.label()),
                            actual: self.infer_expr_type(self.current_owner()?, e).label(),
                        },
                        e.span(),
                    ));
                }
            }
        }
        self.record_decl_local_type(name, *id, *span, ty)?;
        Ok(())
    }

    pub(super) fn check_memory_call(
        &mut self,
        expr: &HirBodyExpr,
        errors: &mut Vec<CompileError>,
    ) -> Result<(), CompileError> {
        let HirExprNode::Call { args, callee } = &expr.node else {
            return Ok(());
        };
        let masked = self.expr_name(callee).as_deref() == Some("mem_write_masked");
        let addr = if masked { 4 } else { 3 };
        if args.len() != addr + 2 || args.iter().any(|a| a.name.is_some()) {
            errors.push(CompileError::lowering_at(
                TirError::TypeMismatch {
                    expected: if masked {
                        "six positional memory arguments"
                    } else {
                        "five positional memory arguments"
                    }
                    .into(),
                    actual: format!("{} arguments", args.len()),
                },
                expr.span(),
            ));
            return Ok(());
        }
        let mem = &args[0].value;
        if !self.root_has_kind(mem, |k| matches!(k, HirLocalKind::Mem)) {
            errors.push(CompileError::lowering_at(
                EirError::MemoryTargetMustBeMem {
                    name: self.expr_name(mem).unwrap_or_else(|| "<expression>".into()),
                },
                mem.span(),
            ));
        }
        let owner = self.current_owner()?;
        let read = matches!(
            self.memory_builtin(expr),
            Some(BuiltinIntrinsic::MemReadSync)
        );
        for arg in args.iter().take(if read { 4 } else { args.len() }) {
            self.check_hardware_value_expr(&arg.value, errors)?;
        }
        for (i, valid, expected) in [
            (
                1,
                matches!(
                    self.infer_expr_type(owner, &args[1].value),
                    TirType::Clock { .. }
                ),
                "Clock",
            ),
            (
                2,
                matches!(self.infer_expr_type(owner, &args[2].value), TirType::Bit)
                    || matches!(&args[2].value.node, HirExprNode::Int(0 | 1)),
                "Bit",
            ),
            (
                addr,
                matches!(
                    self.infer_expr_type(owner, &args[addr].value),
                    TirType::UInt { .. } | TirType::Bits { .. } | TirType::Nat
                ),
                "unsigned address",
            ),
        ] {
            if !valid {
                errors.push(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: expected.into(),
                        actual: self.infer_expr_type(owner, &args[i].value).label(),
                    },
                    args[i].span(),
                ));
            }
        }
        if let TirType::Array { elem, len } = self.infer_expr_type(owner, mem) {
            Self::record_recoverable(errors, self.check_address(owner, &len, &args[addr].value));
            if masked {
                let mask = self.infer_expr_type(owner, &args[3].value);
                let lanes = self.packed_width(&mask);
                let valid = matches!(mask, TirType::UInt { .. } | TirType::Bits { .. })
                    && lanes.is_some_and(|n| {
                        n > 0
                            && match elem.as_ref() {
                                TirType::Array { len, .. } => self.term_value(len) == Some(n),
                                TirType::Bits { .. }
                                | TirType::UInt { .. }
                                | TirType::SInt { .. } => {
                                    self.packed_width(&elem).is_none_or(|w| w > 0 && w % n == 0)
                                }
                                _ => false,
                            }
                    });
                if !valid {
                    errors.push(CompileError::lowering_at(
                        TirError::TypeMismatch {
                            expected: "Bits or UInt mask with one bit per equal lane".into(),
                            actual: mask.label(),
                        },
                        args[3].span(),
                    ));
                }
            }
            let target = &args[addr + 1].value;
            let actual = self.infer_expr_type(owner, target);
            if !read {
                Self::record_recoverable(errors, self.check_hardware_type(&elem, target));
            } else if !self.types_compatible_for_return(&elem, &actual, false) {
                errors.push(CompileError::lowering_at(
                    TirError::TypeMismatch {
                        expected: elem.label(),
                        actual: actual.label(),
                    },
                    target.span(),
                ));
            }
        }
        if read {
            self.check_hardware_drive_target(&args[4].value, errors)?;
        }
        Ok(())
    }

    pub(in crate::tir) fn root_has_kind(
        &self,
        expr: &HirBodyExpr,
        predicate: impl Fn(HirLocalKind) -> bool,
    ) -> bool {
        let Some(owner) = self.current_owner else {
            return false;
        };
        let mut root = expr;
        while let HirExprNode::Field { base, .. }
        | HirExprNode::Index { base, .. }
        | HirExprNode::Group(base) = &root.node
        {
            root = base;
        }
        let Ok(Some(HirResolution::Local(id))) = self.hir.expr_resolution(owner, root) else {
            return false;
        };
        self.hir.local(id).is_some_and(|l| predicate(l.kind))
    }
}
