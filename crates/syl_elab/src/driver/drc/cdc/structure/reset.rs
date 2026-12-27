//! A reset bridge may assert asynchronously on all stages. Verify the
//! complete synchronous release chain backwards before exempting any edge.
use super::canonical_clock;
use crate::eir::{
    EirExpr, EirItem, EirModule, EirPlace, EirPortDomain, EirResetMode, EirResetPolarity,
};
use std::collections::BTreeMap;

fn level(expr: &EirExpr) -> Option<bool> {
    match expr {
        EirExpr::Zero | EirExpr::Int(0) => Some(false),
        EirExpr::Int(1) => Some(true),
        EirExpr::Bool(b) => Some(*b),
        _ => None,
    }
}

pub(super) fn release_chain(
    module: &EirModule,
    items: &[&EirItem],
    aliases: &BTreeMap<String, String>,
    crossing: &syl_sema::SummaryCdcCrossing,
    clock: &str,
) -> Vec<String> {
    let src = crossing.input_port();
    let dst = crossing.output_port();
    let domain = |name: &str| {
        module
            .ports()
            .iter()
            .find(|p| p.name() == name)
            .map(|p| p.domain())
    };
    let Some(EirPortDomain::Reset {
        mode: EirResetMode::Async,
        polarity,
        ..
    }) = domain(src)
    else {
        return vec![];
    };
    let Some(EirPortDomain::Reset {
        mode,
        polarity: output,
        ..
    }) = domain(dst)
    else {
        return vec![];
    };
    if *mode == EirResetMode::Async && output != polarity {
        return vec![];
    }
    // The source polarity selects the asynchronous edge. The reset
    // value of every stage must assert the declared destination level.
    let active = *output == EirResetPolarity::ActiveHigh;
    let mut stages = Vec::new();
    let mut current = canonical_clock(dst, aliases);
    while !stages.contains(&current) {
        let mut drivers = items.iter().filter_map(|item| {
            if let EirItem::ClockedStorage {
                target: EirPlace::Ident(reg),
                clock,
                next,
                reset,
                ..
            } = item
                && *reg == current
            {
                Some((clock, next, reset))
            } else {
                None
            }
        });
        let Some((clk, next, Some(reset))) = drivers.next() else {
            break;
        };
        if drivers.next().is_some()
            || canonical_clock(&clk.fact_key(), aliases) != clock
            || reset.mode() != EirResetMode::Async
            || reset.polarity() != *polarity
            || canonical_clock(&reset.condition().fact_key(), aliases) != src
            || level(reset.value()) != Some(active)
        {
            break;
        }
        stages.push(current);
        if level(next) == Some(!active) && stages.len() >= 2 {
            stages.reverse();
            return stages;
        }
        let EirExpr::Ident(prev) = next else { break };
        current = canonical_clock(prev, aliases);
    }
    vec![]
}

pub(super) fn crosses_domain(module: &EirModule, src: &str, clock: &str) -> bool {
    let domain = |name: &str| {
        module
            .ports()
            .iter()
            .find(|p| p.name() == name)
            .map(|p| p.domain())
    };
    matches!((domain(src),domain(clock)),(Some(EirPortDomain::Reset{domain:Some(a),mode:EirResetMode::Async,..}), Some(EirPortDomain::Clock{domain:b})) if Some(a)!=b.as_ref())
}
