use super::{
    SvExpr, SvPrinter, decimal_literal, format,
    names::{identifier, symbolic},
};
use crate::sv_ir::{SvBinaryOp, SvSelectArm, SvUnaryOp};

impl SvPrinter<'_> {
    // Flatten packed projections onto a single base. SV forbids selecting a
    // part-select again, and a cast/shift can only be used on a read.
    fn projection_base(&mut self, value: &SvExpr) -> bool {
        match value {
            SvExpr::Ident(name) => {
                self.out.push_str(&identifier(name));
                self.out.push('[');
            }
            SvExpr::Slice { value, low, .. } if self.projection_base(value) => {
                self.out.push_str(&format!("({}) + ", symbolic(low)));
            }
            SvExpr::IndexedPartSelect {
                value,
                index,
                width,
            } if self.projection_base(value) => {
                self.out.push('(');
                self.expr(index);
                self.out.push_str(&format!(")*({}) + ", symbolic(width)));
            }
            _ => return false,
        }
        true
    }

    fn render_operand(&mut self, expr: &SvExpr) -> String {
        let start = self.out.len();
        self.expr(expr);
        self.out.split_off(start)
    }

    pub(super) fn expr(&mut self, expr: &SvExpr) {
        match expr {
            SvExpr::Dimension(text) => self.out.push_str(&symbolic(text)),
            SvExpr::Ident(name) => self.out.push_str(&identifier(name)),
            SvExpr::Int(value) => self.out.push_str(&decimal_literal(*value)),
            SvExpr::Bool(value) => {
                if *value {
                    self.out.push_str("1'b1");
                } else {
                    self.out.push_str("1'b0");
                }
            }
            SvExpr::Str(value) => {
                self.out.push_str(&format::quoted(value));
            }
            SvExpr::HighZ => self.out.push_str("'z"),
            SvExpr::Zero => self.out.push_str("'0"),
            SvExpr::Unary { op, expr } => {
                // A comparison to an unsized decimal must not widen the
                // operand before inversion. A cast gives it its own width.
                let sized_not = !self.parameter_default
                    && matches!(op, SvUnaryOp::BitNot | SvUnaryOp::Not)
                    && !matches!(expr.as_ref(), SvExpr::HighZ | SvExpr::Zero);
                if sized_not {
                    self.out.push_str("$unsigned(");
                }
                self.out.push('(');
                if !self.parameter_default && *op == SvUnaryOp::Not {
                    self.out.push('~');
                } else {
                    self.out.push_str(<&'static str>::from(*op));
                }
                if matches!(op, SvUnaryOp::Signed | SvUnaryOp::Unsigned) {
                    self.out.push('(');
                    self.expr(expr);
                    self.out.push(')');
                } else {
                    self.expr(expr);
                }
                self.out.push(')');
                if sized_not {
                    self.out.push(')');
                }
            }
            SvExpr::Binary { op, left, right } => {
                // Comparisons, shift distances and function arguments have
                // self-determined operands in SV. Supply a 65-bit context at
                // the arithmetic itself even when nested under one of them.
                let wide = self.parameter_default && is_wide_nat(expr);
                // Match a widened nat on either side of a comparison. In
                // particular, $clog2 localparams are only 32 bits wide.
                let compare = self.parameter_default
                    && matches!(
                        op,
                        SvBinaryOp::Eq
                            | SvBinaryOp::NotEq
                            | SvBinaryOp::Lt
                            | SvBinaryOp::LtEq
                            | SvBinaryOp::Gt
                            | SvBinaryOp::GtEq
                    );
                // Yosys can evaluate an inner shift or product before it
                // applies a size cast to its result. Size the operands so
                // that every backend computes the same high bits.
                let shift = matches!(op, SvBinaryOp::Shl | SvBinaryOp::Shr | SvBinaryOp::AShr);
                self.out.push('(');
                self.operand(left, wide || (compare && is_wide_nat(right)));
                self.out.push(' ');
                self.out.push_str(<&'static str>::from(*op));
                self.out.push(' ');
                self.operand(right, (wide && !shift) || (compare && is_wide_nat(left)));
                self.out.push(')');
            }
            SvExpr::Mux {
                cond,
                then_value,
                else_value,
            } => {
                self.out.push('(');
                self.expr(cond);
                self.out.push_str(" ? ");
                // A min/max computes a nat even when both branches are
                // narrower parameter overrides. Keep ordinary muxes sized
                // by their hardware context.
                let wide = self.parameter_default && is_wide_nat(expr);
                self.operand(then_value, wide);
                self.out.push_str(" : ");
                self.operand(else_value, wide);
                self.out.push(')');
            }
            SvExpr::Select {
                mode,
                arms,
                default,
            } => {
                self.out.push_str("/* ");
                self.out.push_str(<&'static str>::from(*mode));
                self.out.push_str(" */ ");
                self.select_chain(arms, default);
            }
            SvExpr::Concat(parts) => {
                self.out.push('{');
                for (idx, part) in parts.iter().enumerate() {
                    if idx > 0 {
                        self.out.push_str(", ");
                    }
                    self.expr(part);
                }
                self.out.push('}');
            }
            SvExpr::Slice { value, high, low } => {
                let high = symbolic(high);
                let low = symbolic(low);
                if matches!(value.as_ref(), SvExpr::Ident(_)) {
                    self.expr(value);
                    self.out.push_str(&format!("[{high}:{low}]"));
                } else if self.projection_base(value) {
                    self.out
                        .push_str(&format!("({low}) +: (({high})-({low})+1)]"));
                } else {
                    // A packed expression (including another part-select) cannot
                    // be followed by a Verilog part-select in all backends.
                    self.out.push_str(&format!("(({high})-({low})+1)'(("));
                    self.expr(value);
                    self.out.push_str(&format!(") >> ({low}))"));
                }
            }
            SvExpr::IndexedPartSelect {
                value,
                index,
                width,
            } => {
                let width = symbolic(width);
                if self.projection_base(value) {
                    self.expr(index);
                    self.out.push_str(&format!("*({width}) +: ({width})]"));
                } else {
                    self.out.push_str(&format!("({width})'(("));
                    self.expr(value);
                    self.out.push_str(") >> (");
                    self.expr(index);
                    self.out.push_str(&format!("*({width})))"));
                }
            }
            SvExpr::Index { value, index } => {
                if self.projection_base(value) {
                    self.expr(index);
                    self.out.push(']');
                } else {
                    self.out.push_str("1'((");
                    self.expr(value);
                    self.out.push_str(") >> ");
                    self.expr(index);
                    self.out.push(')');
                }
            }
            SvExpr::Call { name, args } if name == "$part_select" && args.len() == 3 => {
                // An indexed select is bounded by its immediate operand. Pad the
                // high end with X for partial overruns and guard against index
                // truncation by two-state simulators on wholly invalid reads.
                let source = self.render_operand(&args[0]);
                let base = self.render_operand(&args[1]);
                let width = self.render_operand(&args[2]);
                let wire = format!("syl$part{}", self.next_select);
                self.next_select += 1;
                let bits = format!("$bits($unsigned({source}))+({width})");
                self.select_wires.push_str(&format!("  wire [{bits}-1:0] "));
                if let Some(recorder) = &mut self.recorder {
                    recorder.wire(&wire, self.select_wires.len(), bits);
                }
                self.select_wires.push_str(&format!(
                    "{wire} = {{{{{width}{{1'bx}}}}, $unsigned({source})}};\n"
                ));
                self.out.push_str(&format!(
                    "((32'($unsigned({base})) >= $bits({wire})-({width}) || |($unsigned({base}) >> 32)) ? {{{width}{{1'bx}}}} : {wire}[$clog2($bits({wire}))'({base}) +: {width}])"
                ));
            }
            SvExpr::Call { name, args } if name == "$resize" && args.len() == 2 => {
                self.out.push('(');
                self.expr(&args[0]);
                self.out.push_str(")'(");
                self.expr(&args[1]);
                self.out.push(')');
            }
            SvExpr::Call { name, args }
                if name == "$clog2" && self.parameter_default && args.len() == 1 =>
            {
                // $clog2 always returns a signed 32-bit integer, even when
                // nested in a 65-bit natural parameter expression.
                self.out.push_str("65'($clog2(");
                self.expr(&args[0]);
                self.out.push_str("))");
            }
            SvExpr::Call { name, args } => {
                self.out.push_str(name);
                self.out.push('(');
                for (idx, arg) in args.iter().enumerate() {
                    if idx > 0 {
                        self.out.push_str(", ");
                    }
                    self.expr(arg);
                }
                self.out.push(')');
            }
        }
    }

    fn operand(&mut self, expr: &SvExpr, widen: bool) {
        if widen && !is_wide_nat(expr) {
            self.out.push_str("65'(");
            self.expr(expr);
            self.out.push(')');
        } else {
            self.expr(expr);
        }
    }

    fn select_chain(&mut self, arms: &[SvSelectArm], default: &SvExpr) {
        if let Some((arm, rest)) = arms.split_first() {
            self.out.push('(');
            self.expr(&arm.guard);
            self.out.push_str(" ? ");
            self.expr(&arm.value);
            self.out.push_str(" : ");
            self.select_chain(rest, default);
            self.out.push(')');
        } else {
            self.expr(default);
        }
    }
}

pub(super) fn needs_wide_local(expr: &SvExpr) -> bool {
    // A bare $clog2 already has a 32-bit result in [0, 64]. The argument
    // needs a wider context only when it contains its own computation.
    is_wide_nat(expr)
        && !matches!(expr, SvExpr::Call { name, args }
        if name == "$clog2" && matches!(args.as_slice(), [SvExpr::Int(_) | SvExpr::Ident(_)]))
}

fn is_wide_nat(expr: &SvExpr) -> bool {
    use SvBinaryOp::{AShr, Add, Div, Gt, Lt, Mul, Rem, Shl, Shr, Sub};
    match expr {
        SvExpr::Binary { op, .. } => matches!(op, Add | Sub | Mul | Div | Rem | Shl | Shr | AShr),
        SvExpr::Call { name, args } => name == "$clog2" && args.len() == 1,
        SvExpr::Mux {
            cond,
            then_value,
            else_value,
        } => {
            matches!(cond.as_ref(), SvExpr::Binary { op: Lt | Gt, left, right } if left == then_value && right == else_value)
        }
        _ => false,
    }
}
