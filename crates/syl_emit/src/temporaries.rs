//! Keep declarations and expression temporaries in the same generate scope
//! as their uses. In particular a genvar must never escape to its parent.
use crate::sv_ir::{SvBinaryOp, SvExpr, SvItem, printer};

pub(super) fn prepare(items: &mut Vec<SvItem>) {
    prepare_scope(items, &Default::default());
}
fn prepare_scope(items: &mut Vec<SvItem>, parent: &std::collections::BTreeMap<String, String>) {
    let mut temps = Temps {
        memories: parent.clone(),
        ..Default::default()
    };
    for item in items.iter() {
        if let SvItem::MemoryDecl {
            name, elem_width, ..
        } = item
        {
            temps.memories.insert(name.clone(), elem_width.clone());
        }
    }
    for item in items.iter_mut() {
        use SvItem::*;
        match item {
            GenerateIf {
                then_items,
                else_items,
                ..
            } => {
                prepare_scope(then_items, &temps.memories);
                prepare_scope(else_items, &temps.memories);
            }
            GenerateFor { items, .. } => prepare_scope(items, &temps.memories),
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
    memories: std::collections::BTreeMap<String, String>,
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

    // Unsized decimals take the width of their hardware operand. Asking
    // SV for $bits(x + 1) would instead force a 32-bit addition.
    fn width(&self, expr: &SvExpr) -> Option<String> {
        use SvExpr::*;
        match expr {
            Int(_) | Zero | HighZ => None,
            Bool(_) => Some("1".into()),
            Index { value, .. } => match value.as_ref() {
                Ident(name) => Some(
                    self.memories
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| "1".into()),
                ),
                _ => Some("1".into()),
            },
            Slice { high, low, .. } => Some(format!("({high}) - ({low}) + 1")),
            IndexedPartSelect { width, .. } => Some(width.clone()),
            Unary { expr, .. } => self.width(expr),
            Binary { op, left, right } => match op {
                SvBinaryOp::Shl => self.width(left),
                SvBinaryOp::Add
                | SvBinaryOp::Sub
                | SvBinaryOp::Div
                | SvBinaryOp::Rem
                | SvBinaryOp::Mul
                | SvBinaryOp::BitAnd
                | SvBinaryOp::BitXor
                | SvBinaryOp::BitOr => self.width(left).or_else(|| self.width(right)),
                _ => Some("1".into()),
            },
            Mux {
                then_value,
                else_value,
                ..
            } => self.width(then_value).or_else(|| self.width(else_value)),
            Select { arms, default, .. } => self
                .width(default)
                .or_else(|| arms.iter().find_map(|arm| self.width(&arm.value))),
            _ => Some(format!("$bits({})", printer::expression(expr))),
        }
    }

    fn base(&mut self, value: &mut SvExpr) {
        if matches!(value, SvExpr::Ident(_)) {
            return;
        }
        self.expr(value);
        let name = format!("syl$index{}", self.wires.len());
        let rhs = std::mem::replace(value, SvExpr::Ident(name.clone()));
        let width = self
            .width(&rhs)
            .unwrap_or_else(|| format!("$bits({})", printer::expression(&rhs)));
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
