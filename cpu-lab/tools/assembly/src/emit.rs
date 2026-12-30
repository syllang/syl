//! Emit ordinary source only. Scalar, flat cell interfaces are re-exported
//! by name. The Syl frontend validates directions, widths, domains and DRC.
use crate::{
    input::{Host, Input, ident},
    plan::{Binding, Plan},
};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap as Map, BTreeSet};

#[derive(Default)]
pub struct Generated {
    pub text: String,
    pub origins: Map<usize, Vec<String>>,
}
impl Generated {
    pub fn push(&mut self, source: &str, ids: &[&str]) {
        let start = self.text.lines().count() + 1;
        for (n, line) in source.lines().enumerate() {
            self.origins
                .insert(start + n, ids.iter().map(|id| id.to_string()).collect());
            self.text.push_str(line);
            self.text.push('\n');
        }
    }
    pub fn bind(&mut self, b: &Binding, source: &str) {
        self.push(source, &[&b.install, &b.op, &b.implementation]);
    }
}
impl Binding {
    pub fn name(&self) -> &str {
        self.unit.circuit.rsplit('.').next().unwrap()
    }
    pub fn matches(&self, insn: &str) -> String {
        format!(
            "({insn} and 0x{:08x}) eq 0x{:08x}",
            self.decode.mask, self.decode.value
        )
    }
}

fn forward(name: &str, callee: &str, params: &str, ports: &str) -> Result<String> {
    let mut depth = 0;
    let mut args = String::new();
    for field in ports.split(|c| match c {
        '<' => {
            depth += 1;
            false
        }
        '>' => {
            depth -= 1;
            false
        }
        ',' => depth == 0,
        _ => false,
    }) {
        if field.trim().is_empty() {
            continue;
        }
        let key = field
            .split_once(':')
            .context("expected named port")?
            .0
            .trim();
        ensure!(ident(key), "unsupported port {key}");
        args.push_str(&format!("        {key}: {key},\n"));
    }
    Ok(format!(
        "cell {name}({ports}) {{\n    place {callee}<{params}>(\n{args}    )\n}}"
    ))
}

pub fn emit(i: &Input, p: &Plan) -> Result<(Generated, Generated)> {
    let mut top = Generated::default();
    let mut adapter = Generated::default();
    let n = p.slots.len();
    let dma = p.host == Host::Dma;
    let path = match p.host {
        Host::V0 => "cores.inorder.v0.V0",
        Host::P0 => "cores.ooo.p0.P0",
        Host::Dma => &p.slots["channel0"].unit.circuit,
    };
    let (module, cell) = path.rsplit_once('.').unwrap();
    let file = format!("{}.syl", module.replace('.', "/"));
    let src = i
        .sources
        .get(&file)
        .with_context(|| format!("{}: missing source {file}", i.at("@host")))?
        .lines()
        .map(|l| l.split("//").next().unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let ports = src
        .split_once(&format!("cell {cell}<"))
        .and_then(|(_, v)| v.split_once('('))
        .and_then(|(_, v)| v.split_once(')'))
        .with_context(|| format!("expected flat cell declaration in {file}"))?
        .0;
    let mut origins = vec!["@host", file.as_str()];
    origins.extend(p.services.values().map(|s| s.provider.as_str()));
    origins.extend(p.slots.values().map(|b| b.install.as_str()));
    for path in p
        .slots
        .values()
        .map(|b| &b.unit.circuit)
        .collect::<BTreeSet<_>>()
    {
        let ids = p
            .slots
            .values()
            .filter(|b| b.unit.circuit == *path)
            .map(|b| b.implementation.as_str())
            .collect::<Vec<_>>();
        adapter.push(&format!("use {path}"), &ids);
    }
    let top_name = p.host.names().0;
    if dma {
        let ram = &p.services["memory"].endpoint;
        let rr = ram.sharing == "round";
        let l = ram.latency;
        adapter.push(
            &forward(
                &format!("DmaTop<N: nat = {n}, RR: bool = {rr}, L: nat = {l}, D: Domain>"),
                cell,
                "N, RR, L, D",
                ports,
            )?,
            &origins,
        );
        top.push("use bindings.d.DmaTop", &origins);
        top.push(
            &forward(
                &format!("{top_name}<D: Domain>"),
                "DmaTop",
                &format!("{n}, {rr}, {l}, D"),
                &ports.replace("UInt<N>", &format!("UInt<{n}>")),
            )?,
            &origins,
        );
    } else {
        let latency = p.slots["pipe"].unit.latency;
        let rf = p.services["read"].endpoint.latency;
        let params = if p.host == Host::V0 {
            v0(&mut adapter, p);
            let [a, b, c, d] =
                ["early0", "early1", "cmd0", "cmd1"].map(|k| p.slots.contains_key(k));
            format!("{latency}, {rf}, true, true, {a}, {b}, {c}, {d}")
        } else {
            crate::p0::emit(&mut adapter, p)
        };
        top.push(&format!("use {path}"), &origins);
        top.push(&forward(top_name, cell, &params, ports)?, &origins);
    }
    Ok((top, adapter))
}

fn v0(g: &mut Generated, p: &Plan) {
    let mut names = Map::new();
    for b in p.slots.values() {
        if !names.contains_key(&b.op) {
            let symbol = format!("decode_{}", names.len());
            g.bind(
                b,
                &format!(
                    "map {symbol}(word: UInt<32>) -> Bit = {}",
                    b.matches("word")
                ),
            );
            names.insert(b.op.clone(), symbol);
        }
    }
    g.push(
        "cell V0Units<LATENCY: nat, ADD0: bool, ADD1: bool, CFU0: bool, CFU1: bool>(
    clk: in Clock, rst: in Reset<Sync, ActiveHigh>,
    insn0: in UInt<32>, insn1: in UInt<32>,
    lhs: in UInt<32>, rhs: in UInt<32>, lhs1: in UInt<32>, rhs1: in UInt<32>,
    tag: in UInt<32>, start: in Bit, freeze: in Bit, flush: in Bit,
    add0: out Bit, add1: out Bit, sum0: out UInt<32>, sum1: out UInt<32>,
    mul: out Bit, div: out Bit, cfu0: out Bit, cfu1: out Bit,
    ready: out Bit, done: out Bit, done_tag: out UInt<32>, value: out UInt<32>,
    cmd_ready0: in Bit, respond0: in Bit, local_reset0: in Bit,
    cmd_ready1: in Bit, respond1: in Bit, local_reset1: in Bit,
    cmd_valid0: out Bit, count0: out UInt<32>, cmd_valid1: out Bit, count1: out UInt<32>,
) {",
        &["@host"],
    );
    for (idx, suffix) in [(0, ""), (1, "1")] {
        let maps = p
            .slots
            .values()
            .filter(|b| b.site == format!("early{idx}"))
            .collect::<Vec<_>>();
        if maps.is_empty() {
            g.push(&format!("    add{idx} := 0\n    sum{idx} := 0"), &["@host"]);
            continue;
        }
        let mut hits = vec![];
        for (n, b) in maps.iter().enumerate() {
            let hit = format!("decoded_{idx}_{n}");
            g.bind(b, &format!("    let {hit} = {}(insn{idx})", names[&b.op]));
            hits.push(hit);
        }
        g.push(
            &format!(
                "    if ADD{idx} {{
        add{idx} := {}
        sum{idx} := select priority {{",
                hits.join(" or ")
            ),
            &["@host"],
        );
        for (b, hit) in maps.iter().zip(hits) {
            g.bind(
                b,
                &format!(
                    "            {hit} => {}(lhs{suffix}, rhs{suffix}),",
                    b.name()
                ),
            );
        }
        g.push(
            &format!(
                "            default => 0,
        }}
    }} else {{
        add{idx} := 0
        sum{idx} := 0
    }}"
            ),
            &["@host"],
        );
    }
    let mut results = vec![];
    for (site, k) in [
        ("pipe", "mul"),
        ("iter", "div"),
        ("cmd0", "cfu0"),
        ("cmd1", "cfu1"),
    ] {
        let Some(b) = p.slots.get(site) else {
            g.push(&format!("    {k} := 0"), &["@host"]);
            if let Some(j) = site.strip_prefix("cmd") {
                g.push(
                    &format!("    cmd_valid{j} := 0\n    count{j} := 0"),
                    &["@host"],
                );
            }
            continue;
        };
        results.push(k);
        let name = b.name();
        let hit = format!("{}(insn0)", names[&b.op]);
        g.bind(
            b,
            &format!(
                "    signal hit_{k}: Bit
    signal ready_{k}: Bit
    signal live_{k}: Bit
    signal tag_{k}: UInt<32>
    signal val_{k}: UInt<32>
    {k} := hit_{k}"
            ),
        );
        if let Some(j) = site.strip_prefix("cmd") {
            g.bind(
                b,
                &format!("    if CFU{j} {{ hit_{k} := {hit} }} else {{ hit_{k} := 0 }}"),
            );
        } else {
            g.bind(b, &format!("    hit_{k} := {hit}"));
        }
        if site == "pipe" {
            g.bind(
                b,
                &format!(
                    "    place {name}<32, LATENCY>(
        clk: clk, rst: rst, req_valid: start and hit_{k}, req_ready: ready_{k},
        req_lhs: lhs, req_rhs: rhs, req_token: tag, rsp_ready: 1,
        rsp_valid: live_{k}, rsp_value: val_{k}, rsp_token: tag_{k},
        kill_valid: 0, kill_token: 0, stall: freeze, flush: flush,
    )"
                ),
            );
        } else {
            let extra = if let Some(j) = site.strip_prefix("cmd") {
                format!(
                    "permit: 1, local_reset: local_reset{j}, cmd_ready: cmd_ready{j},
        respond: respond{j}, cmd_valid: cmd_valid{j}, count: count{j},"
                )
            } else {
                "advance: not freeze,".into()
            };
            g.bind(
                b,
                &format!(
                    "    place {name}<32>(
        clk: clk, rst: rst, valid: start and hit_{k}, ready: ready_{k},
        tag: tag, lhs: lhs, rhs: rhs, kill: flush, out_ready: 1,
        out_valid: live_{k}, out_tag: tag_{k}, result: val_{k},
        {extra}
    )"
                ),
            );
        }
    }
    let ids = [p.services["write"].provider.as_str()];
    for (out, val, test) in [
        ("ready", "ready", "hit"),
        ("done_tag", "tag", "live"),
        ("value", "val", "live"),
    ] {
        g.push(&format!("    {out} := select priority {{"), &ids);
        for k in &results {
            g.push(&format!("        {test}_{k} => {val}_{k},"), &ids);
        }
        g.push("        default => 0,\n    }", &ids);
    }
    let done = results
        .iter()
        .map(|k| format!("live_{k}"))
        .collect::<Vec<_>>()
        .join(" or ");
    g.push(&format!("    done := {done}\n}}"), &ids);
}
