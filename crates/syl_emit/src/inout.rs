//! A continuous net assignment requires a static target. Decode a run-time
//! selection into independent tri-state drivers on the original inout pins.
use super::sv_ir::{
    SvBinaryOp as Op, SvDirection, SvExpr as E, SvItem as Item, SvParam, SvPort, SvUnaryOp,
    SvWireKind,
};
use std::collections::{BTreeMap, BTreeSet};
use syl_hw::{HwDirection, ParametricHwModule};

pub(super) type Outputs<'a> = BTreeSet<(&'a str, &'a str)>;

pub(super) fn output_ports<'a>(modules: &[&'a ParametricHwModule]) -> Outputs<'a> {
    modules
        .iter()
        .flat_map(|module| {
            module
                .ports()
                .iter()
                .filter(|port| port.direction() == HwDirection::Out)
                .map(|port| (module.name(), port.name()))
        })
        .collect()
}

pub(super) fn decode(
    items: &mut Vec<Item>,
    ports: &[SvPort],
    params: &[SvParam],
    outputs: &Outputs,
) {
    let pins: BTreeMap<_, _> = ports
        .iter()
        .filter(|p| p.direction == SvDirection::InOut)
        .map(|p| (p.name.as_str(), p.width.as_str()))
        .collect();
    if !pins.is_empty() {
        Decoder {
            pins,
            outputs,
            next: 0,
        }
        .scope(items, params.iter().map(|p| p.name.clone()).collect());
    }
}

struct Decoder<'a> {
    pins: BTreeMap<&'a str, &'a str>,
    outputs: &'a Outputs<'a>,
    next: usize,
}

struct Lane {
    name: String,
    count: String,
    index: E,
}

impl Decoder<'_> {
    fn scope(&mut self, items: &mut Vec<Item>, mut constants: BTreeSet<String>) {
        let mut extra = vec![];
        for item in items.iter_mut() {
            match item {
                Item::LocalParam { name, .. } => {
                    constants.insert(name.clone());
                }
                Item::GenerateIf {
                    then_items,
                    else_items,
                    ..
                } => {
                    self.scope(then_items, constants.clone());
                    self.scope(else_items, constants.clone());
                }
                Item::GenerateFor { items, genvar, .. } => {
                    let mut nested = constants.clone();
                    nested.insert(genvar.clone());
                    self.scope(items, nested);
                }
                Item::Assign { lhs, rhs } => {
                    let mut lanes = vec![];
                    self.select(lhs, &constants, &mut lanes);
                    if !lanes.is_empty() {
                        *item = drive(
                            std::mem::replace(lhs, E::Zero),
                            std::mem::replace(rhs, E::Zero),
                            lanes,
                        );
                    }
                }
                Item::Instance(instance) => {
                    for c in &mut instance.connections {
                        if !self
                            .outputs
                            .contains(&(instance.module.as_str(), c.formal.as_str()))
                        {
                            continue;
                        }
                        let mut lanes = vec![];
                        if let Some(width) = self.select(&mut c.actual, &constants, &mut lanes)
                            && !lanes.is_empty()
                        {
                            // A placed output must be instantiated only once.
                            let name = format!("syl$drive{}", self.next);
                            extra.push(Item::Wire {
                                name: name.clone(),
                                width,
                                kind: SvWireKind::IndexBase,
                            });
                            let value = E::Ident(name);
                            let target = std::mem::replace(&mut c.actual, value.clone());
                            extra.push(drive(target, value, lanes));
                        }
                    }
                }
                _ => {}
            }
        }
        items.extend(extra);
    }

    // Each nested projection operates on the previous element's width.
    fn select(
        &mut self,
        target: &mut E,
        constants: &BTreeSet<String>,
        lanes: &mut Vec<Lane>,
    ) -> Option<String> {
        let (value, index, width) = match target {
            E::Ident(name) => return self.pins.get(name.as_str()).map(|width| width.to_string()),
            E::Slice { value, high, low } => {
                self.select(value, constants, lanes)?;
                return Some(format!("({high})-({low})+1"));
            }
            E::Index { value, index } => (value, index, "1".to_string()),
            E::IndexedPartSelect {
                value,
                index,
                width,
            } => (value, index, width.clone()),
            _ => return None,
        };
        let parent = self.select(value, constants, lanes)?;
        if !matches!(index.as_ref(), E::Int(_) | E::Zero | E::Bool(_))
            && !matches!(index.as_ref(), E::Ident(n) if constants.contains(n))
        {
            let name = format!("syl$lane{}", self.next);
            self.next += 1;
            lanes.push(Lane {
                index: std::mem::replace(index.as_mut(), E::Ident(name.clone())),
                name,
                count: format!("({parent}) / ({width})"),
            });
        }
        Some(width)
    }
}

fn binary(op: Op, left: E, right: E) -> E {
    E::Binary {
        op,
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn drive(lhs: E, rhs: E, lanes: Vec<Lane>) -> Item {
    // A nonnumeric selector drives no pin. The unsigned cast preserves
    // the index's own arithmetic width before matching the full lane number.
    let wide = |expr| E::Call {
        name: "$resize".into(),
        args: vec![E::Int(64), expr],
    };
    let mut selected = lanes
        .iter()
        .map(|lane| {
            let index = E::Unary {
                op: SvUnaryOp::Unsigned,
                expr: Box::new(lane.index.clone()),
            };
            binary(Op::CaseEq, wide(index), wide(E::Ident(lane.name.clone())))
        })
        .reduce(|a, b| binary(Op::AndAnd, a, b))
        .unwrap();

    // Some synthesizers remove an inner tri-state when another enable
    // drives the physical pin. Keep both conditions on the outer driver.
    if let Some(enable) = enable(&rhs) {
        selected = binary(Op::AndAnd, selected, enable);
    }
    let mut item = Item::Assign {
        lhs,
        rhs: E::Mux {
            cond: Box::new(selected),
            then_value: Box::new(rhs),
            else_value: Box::new(E::HighZ),
        },
    };
    for lane in lanes.into_iter().rev() {
        item = Item::GenerateFor {
            label: format!("gen_{}", lane.name),
            genvar: lane.name,
            start: E::Int(0),
            end: E::Dimension(lane.count),
            items: vec![item],
        };
    }
    item
}

fn enable(value: &E) -> Option<E> {
    fn combine(cond: &E, yes: Option<E>, no: Option<E>) -> Option<E> {
        match (yes, no) {
            (None, None) => None,
            (None, Some(E::Bool(false))) => Some(cond.clone()),
            (yes, no) => Some(E::Mux {
                cond: Box::new(cond.clone()),
                then_value: Box::new(yes.unwrap_or(E::Bool(true))),
                else_value: Box::new(no.unwrap_or(E::Bool(true))),
            }),
        }
    }
    match value {
        E::HighZ => Some(E::Bool(false)),
        E::Call { name, args } if name == "$resize" && args.len() == 2 => enable(&args[1]),
        E::Mux {
            cond,
            then_value,
            else_value,
        } => combine(cond, enable(then_value), enable(else_value)),
        E::Select { arms, default, .. } => arms.iter().rev().fold(enable(default), |rest, arm| {
            combine(&arm.guard, enable(&arm.value), rest)
        }),
        _ => None,
    }
}
