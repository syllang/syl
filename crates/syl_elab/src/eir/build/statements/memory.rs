use super::{EirBuilder, Env};
use crate::{
    CompileError, EirError,
    const_eval::ConstValue,
    eir::{EirExpr, EirItem, EirPlace},
    program::{ElabExpr, ElabExprNode},
};

impl<C: crate::const_eval::ConstValueElaborator + ?Sized> EirBuilder<'_, C> {
    pub(super) fn emit_mem(
        &self,
        stmt: &crate::program::ElabStmt,
        env: &mut Env,
    ) -> Result<Vec<EirItem>, CompileError> {
        let crate::program::ElabStmt::Mem {
            name,
            ty,
            attrs,
            init,
            span,
        } = stmt
        else {
            unreachable!("memory declaration")
        };
        let span = *span;
        let ty = self.subst_type_vars(ty, &env.type_replacements);
        let (len, elem) = ty
            .array()
            .ok_or_else(|| CompileError::lowering_at(EirError::MemoryRequiresArrayType, span))?;
        let name_physical = env.local_name(name);
        let init = init
            .iter()
            .flat_map(|v| v.iter())
            .map(|e| {
                let invalid =
                    || CompileError::lowering_at(EirError::InvalidElaborationExpression, e.span());
                let (magnitude, negative) = match &e.node {
                    ElabExprNode::Unary {
                        op: crate::mir::MirUnaryOp::Neg,
                        expr,
                    } if elem.type_name() == Some("SInt") => (expr.as_ref(), true),
                    _ => (e, false),
                };
                let value = if let ElabExprNode::Int(n) = magnitude.node {
                    n
                } else {
                    match self.elab_const_value(magnitude, env)? {
                        ConstValue::Nat(n) => u128::from(n),
                        // Inline images store u128. A wider word can still
                        // initialize memory if all of its high bits are zero.
                        ConstValue::Word(word) => word.to_u128().ok_or_else(invalid)?,
                        _ => return Err(invalid()),
                    }
                };
                if !negative {
                    return Ok(value);
                }
                // Parameterized words are narrowed when their width is bound.
                let width = self.width(env.owner, elem).parse::<u32>().unwrap_or(128);
                if !(1..=128).contains(&width) {
                    return Err(invalid());
                }
                Ok(value.wrapping_neg() & (u128::MAX >> (128 - width)))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let init_file = attrs
            .iter()
            .find(|a| a.name == "mem_init_file")
            .and_then(|a| {
                if let syl_hir::HirExprNode::Str(path) = &a.args.first()?.node {
                    Some(path.clone())
                } else {
                    None
                }
            });
        let item = EirItem::MemoryDecl {
            init,
            init_file,
            name: name_physical.clone(),
            elem_width: self.width_bound(env.owner, elem),
            depth: self.length_bound(env.owner, len),
            origin: env.origin(span).with_field(name).with_attrs(attrs),
        };
        env.declare_memory_name(&name_physical);
        env.insert(name, EirExpr::ident(name_physical), ty);
        env.vars
            .get_mut(name)
            .expect("memory just inserted")
            .is_memory = true;
        Ok(vec![item])
    }

    pub(super) fn try_emit_memory_stmt(
        &self,
        expr: &ElabExpr,
        env: &Env,
    ) -> Result<Option<Vec<EirItem>>, CompileError> {
        let masked = self.builtin_stmt_args(expr, env, "mem_write_masked");
        let offset = usize::from(masked.is_some());
        let (args, read) =
            if let Some(args) = masked.or_else(|| self.builtin_stmt_args(expr, env, "mem_write")) {
                (args, false)
            } else if let Some(args) = self.builtin_stmt_args(expr, env, "mem_read_sync") {
                (args, true)
            } else {
                return Ok(None);
            };
        if args.len() != 5 + offset || args.iter().any(|a| a.name.is_some()) {
            return Err(CompileError::lowering_at(
                EirError::MemoryOpStatementOnly,
                expr.span(),
            ));
        }
        let mut memory_arg = &args[0].value;
        while let ElabExprNode::Group(inner) = &memory_arg.node {
            memory_arg = inner;
        }
        let ElabExprNode::Ident(name) = &memory_arg.node else {
            return Err(CompileError::lowering_at(
                EirError::MemoryTargetMustBeMem {
                    name: "<expression>".into(),
                },
                expr.span(),
            ));
        };
        let var = env.var(name).filter(|v| v.is_memory).ok_or_else(|| {
            CompileError::lowering_at(
                EirError::MemoryTargetMustBeMem { name: name.clone() },
                expr.span(),
            )
        })?;
        let memory = var.code.fact_key();
        let clock = self.elab_expr(&args[1].value, env);
        let enable = self.elab_expr(&args[2].value, env);
        let addr = self.elab_expr(&args[3 + offset].value, env);
        self.check_expanded_bound(
            self.memory_depth(&var.code, env).map(|n| (n, 1)),
            &addr,
            args[3 + offset].value.span(),
            env,
        );
        let mut reads = Vec::new();
        for arg in &args[2..if read { 4 } else { 5 + offset }] {
            reads.extend(self.elab_read_places(&arg.value, env));
        }
        reads.sort_by_key(EirExpr::fact_key);
        reads.dedup_by_key(|r| r.fact_key());
        let origin = env.origin(expr.span());
        if !read {
            let mask = if offset == 1 {
                let m = &args[3].value;
                let ty = env
                    .owner
                    .and_then(|o| self.program.expr_type(o, m))
                    .and_then(|t| self.tir_to_mir_type(t, m.span()));
                let n = ty
                    .as_ref()
                    .and_then(|t| self.first_type_arg(t))
                    .map(|t| self.type_value(env.owner, t))
                    .ok_or_else(|| {
                        CompileError::lowering_at(EirError::InvalidElaborationExpression, m.span())
                    })?;
                let (_, elem) = var.ty.array().expect("memory array");
                let width = self.width(env.owner, elem);
                Some((
                    self.elab_expr(m, env),
                    n.clone(),
                    format!("({width})/({n})"),
                ))
            } else {
                None
            };
            return Ok(Some(vec![EirItem::MemoryWrite {
                mask,
                clock,
                memory,
                enable,
                addr,
                data: self.elab_expr(&args[4 + offset].value, env),
                reads,
                origin,
            }]));
        }
        let (_, elem) = var.ty.array().expect("memory declaration requires array");
        let rd_reg = env.unique_label(&format!("{memory}_rd"), expr.span());
        let rd_value = EirExpr::ident(&rd_reg);
        Ok(Some(vec![
            EirItem::Storage {
                width: self.width_bound(env.owner, elem),
                name: rd_reg.clone(),
                origin: origin.clone(),
            },
            EirItem::MemorySyncRead {
                clock,
                memory,
                enable,
                addr,
                target: EirPlace::Ident(rd_reg),
                reads,
                origin: origin.clone(),
            },
            EirItem::Drive {
                lhs: self.place_expr(&args[4 + offset].value, env)?,
                rhs: rd_value.clone(),
                reads: vec![rd_value],
                origin,
            },
        ]))
    }
}
