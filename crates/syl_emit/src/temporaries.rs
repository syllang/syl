//! Keep declarations and expression temporaries in the same generate scope
//! as their uses. In particular a genvar must never escape to its parent.
use crate::sv_ir::{SvExpr, SvItem, printer};

pub(super) fn prepare(items: &mut Vec<SvItem>) {
    let mut temps = Temps::default();
    for item in items.iter_mut() {
        use SvItem::*;
        match item {
            Assign { rhs, .. } => temps.expr(rhs),
            AlwaysReg {
                clock, next, reset, ..
            } => {
                temps.expr(clock);
                temps.expr(next);
                if let Some(reset) = reset {
                    temps.expr(&mut reset.condition);
                    temps.expr(&mut reset.value);
                }
            }
            MemoryWrite {
                clock,
                enable,
                addr,
                data,
                ..
            } => {
                for expr in [clock, enable, addr, data] {
                    temps.expr(expr);
                }
            }
            MemorySyncRead {
                clock,
                enable,
                addr,
                ..
            } => {
                for expr in [clock, enable, addr] {
                    temps.expr(expr);
                }
            }
            ClockedMessages {
                clock,
                logs,
                assertions,
            } => {
                temps.expr(clock);
                for message in logs.iter_mut().chain(assertions) {
                    temps.expr(&mut message.trigger);
                    for piece in &mut message.pieces {
                        if let syl_hw::FormatPiece::Value { expr, .. } = piece {
                            temps.expr(expr);
                        }
                    }
                }
            }
            Instance(instance) => {
                for connection in &mut instance.connections {
                    temps.expr(&mut connection.actual);
                }
            }
            _ => {}
        }
    }
    items.extend(temps.wires);
    items.extend(temps.assigns);
    items.sort_by_key(|item| {
        !matches!(
            item,
            SvItem::LocalParam { .. }
                | SvItem::Wire { .. }
                | SvItem::Reg { .. }
                | SvItem::MemoryDecl { .. }
        )
    });
}

#[derive(Default)]
struct Temps {
    wires: Vec<SvItem>,
    assigns: Vec<SvItem>,
}

impl Temps {
    fn expr(&mut self, expr: &mut SvExpr) {
        use SvExpr::*;
        match expr {
            Unary { expr, .. } => self.expr(expr),
            Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Mux {
                cond,
                then_value,
                else_value,
            } => {
                self.expr(cond);
                self.expr(then_value);
                self.expr(else_value);
            }
            Select { arms, default, .. } => {
                for arm in arms {
                    self.expr(&mut arm.guard);
                    self.expr(&mut arm.value);
                }
                self.expr(default);
            }
            Concat(parts) | Call { args: parts, .. } => {
                for part in parts {
                    self.expr(part);
                }
            }
            Slice { value, .. } => self.base(value),
            Index { value, index } | IndexedPartSelect { value, index, .. } => {
                self.base(value);
                self.expr(index);
            }
            _ => {}
        }
    }

    fn base(&mut self, value: &mut SvExpr) {
        if matches!(value, SvExpr::Ident(_)) {
            return;
        }
        self.expr(value);
        let name = format!("syl$index{}", self.wires.len());
        let rhs = std::mem::replace(value, SvExpr::Ident(name.clone()));
        let width = match &rhs {
            SvExpr::Slice { high, low, .. } => format!("({high}) - ({low}) + 1"),
            SvExpr::Index { .. } => "1".into(),
            SvExpr::IndexedPartSelect { width, .. } => width.clone(),
            _ => format!("$bits({})", printer::expression(&rhs)),
        };
        self.wires.push(SvItem::Wire {
            width,
            name: name.clone(),
        });
        self.assigns.push(SvItem::Assign {
            lhs: SvExpr::Ident(name),
            rhs,
        });
    }
}
