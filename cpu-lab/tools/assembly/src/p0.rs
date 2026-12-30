//! P0 has two admission ports but one physical issue port. Its generated
//! decoder supplies operation selectors rather than instruction bits.
use crate::{emit::Generated, input::Input, plan::Plan};
use anyhow::{Context, Result, ensure};

pub fn validate(i: &Input, p: &Plan) -> Result<()> {
    // The host publishes reserved instruction cubes as a Syl map. Accept
    // only this restricted ABI and fail closed on other guard expressions.
    let file = "cores/ooo/base.syl";
    let src = i
        .sources
        .get(file)
        .context("P0 requires cores/ooo/base.syl")?;
    let mut lines = src
        .lines()
        .enumerate()
        .map(|(line, s)| (line + 1, s.split("//").next().unwrap().trim()))
        .filter(|(_, s)| !s.is_empty());
    ensure!(
        lines
            .next()
            .is_some_and(|(_, s)| s == "map p_base(w: UInt<32>) -> Bit ="),
        "invalid {file} map signature"
    );
    let mut cubes = 0;
    for (row, line) in lines {
        let (mask, value) = line
            .strip_suffix(" or")
            .unwrap_or(line)
            .strip_prefix("((w and 0x")
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.split_once(") eq 0x"))
            .with_context(|| format!("{file}:{row}: unsupported reserved decoder expression"))?;
        let mask = u32::from_str_radix(mask, 16)?;
        let value = u32::from_str_radix(value, 16)?;
        for (id, op) in &i.spec.ops {
            ensure!(
                (op.value ^ value) & op.mask & mask != 0,
                "{}: overlapping decode {id} with reserved P0 operation at {file}:{row}",
                i.at(id)
            );
        }
        cubes += 1;
    }
    ensure!(cubes > 0, "empty P0 reserved decoder");
    let slots = &p.slots;
    if let (Some(a), Some(b)) = (slots.get("early0"), slots.get("early1")) {
        ensure!(
            a.implementation == b.implementation && a.op == b.op,
            "{}: P0 shares a single issue port with {}",
            i.at(&a.install),
            i.at(&b.install)
        );
    }
    Ok(())
}

pub fn emit(g: &mut Generated, p: &Plan) -> String {
    g.push(
        "map p_extension(w: UInt<32>) -> UInt<3> = select priority {",
        &["@host"],
    );
    for (site, code) in [
        ("early0", 1),
        ("early1", 1),
        ("iter", 2),
        ("cmd0", 3),
        ("cmd1", 4),
        ("pipe", 5),
    ] {
        if site == "early1" && p.slots.contains_key("early0") {
            continue;
        }
        if let Some(b) = p.slots.get(site) {
            g.bind(b, &format!("    {} => {code},", b.matches("w")));
        }
    }
    g.push("    default => 0,\n}", &["@host"]);
    let ids = [p.services["write"].provider.as_str()];
    g.push(
        "cell P0Execute<LATENCY: nat = 1, CFU0: bool = true, CFU1: bool = true, ADD0: bool = true, ADD1: bool = true>(
    clk: in Clock, rst: in Reset<Sync, ActiveHigh>,
    flush: in Bit, advance: in Bit,
    valid: in Bit, ready: out Bit, tag: in UInt<32>,
    lhs: in UInt<32>, rhs: in UInt<32>, alu: in UInt<32>,
    mul: in Bit, add4_en: in Bit, freeze: in Bit, cfu0: in Bit, cfu1: in Bit,
    cmd_ready0: in Bit, respond0: in Bit, local_reset0: in Bit,
    cmd_ready1: in Bit, respond1: in Bit, local_reset1: in Bit,
    cmd_valid0: out Bit, count0: out UInt<32>, cmd_valid1: out Bit, count1: out UInt<32>,
    result_valid: out Bit, result_tag: out UInt<32>, result: out UInt<32>,
) {
    reg occupied: Bit reset(rst, 0)
    reg identity: UInt<32> reset(rst, 0)
    reg payload: UInt<32> reset(rst, 0)",
        &["@host"],
    );
    // Each earlier source can hold later results in the corresponding unit.
    // The first source can therefore accept an unconditional drain.
    let mut allow = "1".to_owned();
    let mut order = Vec::new();
    for (site, k) in [
        ("pipe", "mul"),
        ("iter", "freeze"),
        ("cmd0", "cfu0"),
        ("cmd1", "cfu1"),
    ] {
        let Some(b) = p.slots.get(site) else {
            if site == "iter" {
                continue;
            }
            let j = site.strip_prefix("cmd").unwrap();
            g.push(
                &format!("    cmd_valid{j} := 0\n    count{j} := 0"),
                &["@host"],
            );
            continue;
        };
        order.push(k);
        let name = b.name();
        g.bind(
            b,
            &format!(
                "    signal req_{k}: Bit
    signal live_{k}: Bit
    signal token_{k}: UInt<32>
    signal data_{k}: UInt<32>"
            ),
        );
        if site == "pipe" {
            g.bind(
                b,
                &format!(
                    "    place {name}<32, LATENCY>(
        clk: clk, rst: rst, req_valid: valid and mul, req_ready: req_mul,
        req_lhs: lhs, req_rhs: rhs, req_token: tag, rsp_ready: 1,
        rsp_valid: live_mul, rsp_value: data_mul, rsp_token: token_mul,
        kill_valid: 0, kill_token: 0, stall: 0, flush: flush,
    )"
                ),
            );
        } else {
            let (extra, hit) = if let Some(j) = site.strip_prefix("cmd") {
                g.bind(
                    b,
                    &format!(
                        "    signal fire_{k}: Bit
    if CFU{j} {{ fire_{k} := valid and {k} }} else {{ fire_{k} := 0 }}"
                    ),
                );
                (
                    format!(
                        "permit: 1, local_reset: local_reset{j}, cmd_ready: cmd_ready{j},
        respond: respond{j}, cmd_valid: cmd_valid{j}, count: count{j},"
                    ),
                    format!("fire_{k}"),
                )
            } else {
                ("advance: advance,".into(), "valid and freeze".into())
            };
            g.bind(
                b,
                &format!(
                    "    place {name}<32>(
        clk: clk, rst: rst, valid: {hit}, ready: req_{k},
        tag: tag, lhs: lhs, rhs: rhs, kill: flush, out_ready: {allow},
        out_valid: live_{k}, out_tag: token_{k}, result: data_{k},
        {extra}
    )"
                ),
            );
        }
        allow = if site == "pipe" {
            "not live_mul".into()
        } else {
            format!("{allow} and not live_{k}")
        };
    }
    g.push("    signal selected: UInt<32>", &ids);
    if let Some(b) = p.slots.get("early0").or_else(|| p.slots.get("early1")) {
        g.bind(
            b,
            &format!(
                "    if ADD0 || ADD1 {{
        selected := select priority {{ add4_en => {}(lhs, rhs), default => alu, }}
    }} else {{
        selected := alu
    }}",
                b.name()
            ),
        );
    } else {
        g.push("    selected := alu", &ids);
    }
    g.push(
        &format!(
            "    let drain = {allow}
    let available = not occupied or drain
    let capture = valid and available and not (mul or freeze or cfu0 or cfu1)
    next occupied := not flush and (capture or (occupied and not drain))
    next identity := select priority {{ capture => tag, default => identity, }}
    next payload := select priority {{"
        ),
        &ids,
    );
    g.push(
        "        capture => selected,
        default => payload,
    }
    result_valid := not flush and (occupied or not drain)",
        &ids,
    );
    for (out, prefix, cond, fallback) in [
        ("ready", "req", "", "available"),
        ("result", "data", "live_", "payload"),
        ("result_tag", "token", "live_", "identity"),
    ] {
        g.push(&format!("    {out} := select priority {{"), &ids);
        for k in &order {
            g.push(&format!("        {cond}{k} => {prefix}_{k},"), &ids);
        }
        g.push(&format!("        default => {fallback},\n    }}"), &ids);
    }
    g.push("}", &ids);
    let [a, b, c, d] = ["early0", "early1", "cmd0", "cmd1"].map(|k| p.slots.contains_key(k));
    format!(
        "{}, {}, {a}, {b}, {c}, {d}",
        p.slots["pipe"].unit.latency, p.services["read"].endpoint.latency
    )
}
