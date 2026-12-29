//! SMTBMC is a two-state backend. Reject tri-state expressions on the concrete
//! signal and property paths before running a tool that may reinterpret Z.
use super::Result;
use syl_sim::{Selector, SimDesign, SimExpr as Expr, SimTarget};
use syl_span::{Diagnostic, Span};

pub(super) fn check(design: &SimDesign) -> Result<()> {
    let unsupported = |span: Span| {
        Box::new(
            Diagnostic::new(span, "formal does not support high-impedance (Z) values")
                .with_code("E_FORMAL")
                .with_source("sylc"),
        )
    };
    for assign in &design.comb {
        if high_z(&assign.value) || in_target(&assign.target) {
            return Err(unsupported(assign.span));
        }
    }
    for reg in &design.regs {
        if high_z(&reg.next) {
            return Err(unsupported(reg.next_span));
        }
        if reg.reset.as_ref().is_some_and(|(_, value)| high_z(value)) {
            return Err(unsupported(reg.source.span()));
        }
    }
    for a in &design.assertions {
        if high_z(&a.condition) {
            return Err(unsupported(a.source.span()));
        }
    }
    for mem in &design.memories {
        // Relative $readmemh paths resolve under the solver's work tree.
        // Never silently prove or replay against a different image.
        if mem.init_file.is_some() {
            return Err(Box::new(
                Diagnostic::new(
                    mem.source.span(),
                    "formal does not support @mem_init_file, use an inline initializer",
                )
                .with_code("E_FORMAL")
                .with_source("sylc"),
            ));
        }
        if mem.writes.iter().any(|p| {
            high_z(&p.data)
                || high_z(&p.enable)
                || high_z(&p.address)
                || p.mask.as_ref().is_some_and(|(mask, _)| high_z(mask))
        }) || mem
            .sync_reads
            .iter()
            .any(|p| high_z(&p.enable) || high_z(&p.address) || in_target(&p.target))
            || mem.comb_reads.iter().any(|p| high_z(&p.address))
        {
            return Err(unsupported(mem.source.span()));
        }
    }
    Ok(())
}

fn in_target(target: &SimTarget) -> bool {
    target.selectors.iter().any(in_selector)
}

fn in_selector(selector: &Selector) -> bool {
    matches!(selector, Selector::Index {index, ..} if high_z(index))
}

fn high_z(expr: &Expr) -> bool {
    match expr {
        Expr::HighZ => true,
        Expr::Read(t) => in_target(t),
        Expr::Unary { expr, .. } | Expr::Resize { expr, .. } => high_z(expr),
        Expr::PartSelect { value, base, .. } => high_z(value) || high_z(base),
        Expr::Binary { left, right, .. } => high_z(left) || high_z(right),
        Expr::Mux {
            cond,
            then_value,
            else_value,
        } => high_z(cond) || high_z(then_value) || high_z(else_value),
        Expr::Select { arms, default, .. } => {
            high_z(default)
                || arms
                    .iter()
                    .any(|(guard, value)| high_z(guard) || high_z(value))
        }
        Expr::Concat(parts) => parts.iter().any(high_z),
        Expr::Project { value, selector } => high_z(value) || in_selector(selector),
        Expr::Int(_) | Expr::Bool(_) | Expr::Zero | Expr::MemoryRead { .. } => false,
    }
}
