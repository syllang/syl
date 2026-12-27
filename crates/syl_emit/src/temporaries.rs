//! Keep declarations and expression temporaries in the same generate scope
//! as their uses. In particular a genvar must never escape to its parent.
use crate::sv_ir::{SvBinaryOp, SvExpr, SvItem, SvPort, SvUnaryOp, SvWireKind, printer};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn prepare(items: &mut Vec<SvItem>, ports: &[SvPort]) {
    let mut scope = Scope::default();
    for port in ports {
        if port.width == "1" {
            scope.scalars.insert(port.name.clone());
        }
    }
    prepare_scope(items, &scope);
}

#[derive(Clone, Default)]
struct Scope {
    memories: BTreeMap<String, String>,
    scalars: BTreeSet<String>,
    genvars: BTreeSet<String>,
}

impl Scope {
    // Assignment targets and instance output connections must keep the
    // original net. A temporary containing a copy would lose the driver.
    fn packed_target(&self, expr: &mut SvExpr) {
        let Some((mut base, mut high, mut low)) = self.static_select(expr) else {
            return;
        };
        let mut nested = false;
        while let Some((parent, _, offset)) = self.static_select(base) {
            high = format!("({offset}) + ({high})");
            low = format!("({offset}) + ({low})");
            base = parent;
            nested = true;
        }
        let SvExpr::Ident(name) = base else {
            return;
        };
        if self.memories.contains_key(name) {
            return;
        }
        if self.scalars.contains(name) {
            // A checked select of a scalar can only denote the scalar itself.
            *expr = base.clone();
        } else if nested {
            *expr = SvExpr::Slice {
                value: Box::new(base.clone()),
                high,
                low,
            };
        }
    }

    fn static_select<'a>(&self, expr: &'a SvExpr) -> Option<(&'a SvExpr, String, String)> {
        let index_text = |index: &SvExpr| {
            (matches!(index, SvExpr::Int(_))
                || matches!(index, SvExpr::Ident(name) if self.genvars.contains(name)))
            .then(|| printer::expression(index))
        };
        match expr {
            SvExpr::Slice { value, high, low } => Some((value, high.clone(), low.clone())),
            SvExpr::Index { value, index } => {
                let bit = index_text(index)?;
                Some((value, bit.clone(), bit))
            }
            SvExpr::IndexedPartSelect {
                value,
                index,
                width,
            } => {
                let low = format!("({}) * ({width})", index_text(index)?);
                Some((value, format!("({low}) + ({width}) - 1"), low))
            }
            _ => None,
        }
    }
}

fn prepare_scope(items: &mut Vec<SvItem>, parent: &Scope) {
    let mut temps = Temps {
        scope: parent.clone(),
        ..Default::default()
    };
    let mut split = BTreeSet::new();
    for item in items.iter() {
        match item {
            SvItem::MemoryDecl {
                name, elem_width, ..
            } => {
                temps
                    .scope
                    .memories
                    .insert(name.clone(), elem_width.clone());
            }
            SvItem::Wire { name, width, .. } | SvItem::Reg { name, width } if width == "1" => {
                temps.scope.scalars.insert(name.clone());
            }
            _ => {}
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
                prepare_scope(then_items, &temps.scope);
                prepare_scope(else_items, &temps.scope);
            }
            GenerateFor { items, genvar, .. } => {
                let mut nested = temps.scope.clone();
                nested.genvars.insert(genvar.clone());
                prepare_scope(items, &nested);
            }
            Assign { lhs, rhs } => {
                temps.scope.packed_target(lhs);
                temps.expr(rhs);
                // Verilator 5.032 tracks even v[1] = ~v[0] as a whole-wire loop.
                if let Some(name) = static_part(lhs)
                    && reads_part(rhs, name)
                {
                    split.insert(name.to_owned());
                }
            }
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
                mask,
                ..
            } => {
                if let Some((value, ..)) = mask {
                    temps.expr(value);
                }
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
                    temps.scope.packed_target(&mut connection.actual);
                    temps.expr(&mut connection.actual);
                }
            }
            _ => {}
        }
    }
    for item in items.iter_mut() {
        if let SvItem::Wire { name, kind, .. } = item
            && split.contains(name)
            && !temps.dynamic.contains(name)
        {
            *kind = SvWireKind::Split;
        }
    }
    items.extend(temps.wires);
    items.extend(temps.assigns);
    items.sort_by_key(|item| {
        !matches!(
            item,
            SvItem::Attributes(_)
                | SvItem::LocalParam { .. }
                | SvItem::Wire { .. }
                | SvItem::Reg { .. }
                | SvItem::MemoryDecl { .. }
        )
    });
}

fn static_part(expr: &SvExpr) -> Option<&str> {
    let value = match expr {
        SvExpr::Slice { value, .. } => value,
        SvExpr::Index { value, index } if matches!(index.as_ref(), SvExpr::Int(_)) => value,
        _ => return None,
    };
    match value.as_ref() {
        SvExpr::Ident(name) => Some(name),
        _ => None,
    }
}

fn reads_part(expr: &SvExpr, name: &str) -> bool {
    match expr {
        SvExpr::Unary { expr, .. } => reads_part(expr, name),
        SvExpr::Binary { left, right, .. } => reads_part(left, name) || reads_part(right, name),
        _ => static_part(expr) == Some(name),
    }
}

#[derive(Default)]
struct Temps {
    scope: Scope,
    dynamic: BTreeSet<String>,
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
            Slice { value, high, low } => {
                *expr = self.project(value, true, &|value| Slice {
                    value,
                    high: high.clone(),
                    low: low.clone(),
                });
            }
            Index { value, index } => {
                self.expr(index);
                // Distributing a nested index expression can double its size at each level.
                let simple = matches!(index.as_ref(), Int(_) | Ident(_));
                *expr = self.project(value, simple, &|value| Index {
                    value,
                    index: index.clone(),
                });
            }
            IndexedPartSelect { value, index, .. } => {
                self.base(value);
                self.expr(index);
                self.record_index(value, index);
            }
            _ => {}
        }
    }

    // A variable bit range prevents Verilator from splitting the declaration.
    fn record_index(&mut self, value: &SvExpr, index: &SvExpr) {
        if let SvExpr::Ident(name) = value
            && !matches!(index, SvExpr::Int(_))
        {
            self.dynamic.insert(name.clone());
        }
    }

    fn project(
        &mut self,
        value: &mut SvExpr,
        distribute: bool,
        select: &impl Fn(Box<SvExpr>) -> SvExpr,
    ) -> SvExpr {
        use SvExpr::*;
        match std::mem::replace(value, Zero) {
            Unary {
                op: op @ (SvUnaryOp::BitNot | SvUnaryOp::Not),
                mut expr,
            } => Unary {
                op,
                expr: Box::new(self.project(&mut expr, distribute, select)),
            },
            // Unsized operands need the context of the full binary operation.
            Binary {
                op: op @ (SvBinaryOp::BitAnd | SvBinaryOp::BitOr | SvBinaryOp::BitXor),
                mut left,
                mut right,
            } if distribute && self.width(&left).is_some() && self.width(&right).is_some() => {
                Binary {
                    op,
                    left: Box::new(self.project(&mut left, distribute, select)),
                    right: Box::new(self.project(&mut right, distribute, select)),
                }
            }
            mut base => {
                self.base(&mut base);
                let result = select(Box::new(base));
                if let Index { value, index } = &result {
                    self.record_index(value, index);
                }
                result
            }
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
                    self.scope
                        .memories
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| "1".into()),
                ),
                _ => Some("1".into()),
            },
            Slice { high, low, .. } => Some(format!("({high}) - ({low}) + 1")),
            IndexedPartSelect { width, .. } => Some(width.clone()),
            Unary { expr, .. } => self.width(expr),
            Call { name, args } if name == "$resize" && args.len() == 2 => {
                Some(printer::expression(&args[0]))
            }
            Call { name, args } if name == "$part_select" && args.len() == 3 => {
                Some(printer::expression(&args[2]))
            }
            Binary { op, left, right } => match op {
                SvBinaryOp::Shl | SvBinaryOp::Shr | SvBinaryOp::AShr => self.width(left),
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
        // SV scalars have no packed dimension. Give them a [0:0] temporary.
        if matches!(value, SvExpr::Ident(name) if !self.scope.scalars.contains(name)) {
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
            kind: SvWireKind::IndexBase,
        });
        self.assigns.push(SvItem::Assign {
            lhs: SvExpr::Ident(name),
            rhs,
        });
    }
}
