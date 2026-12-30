//! Resolve installation sites, then endpoint requests, then transport timing.
//! The backend only receives the resulting immutable plan.
use crate::input::{Host, Input, Offer, Op, Protocol, Unit};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Debug, Serialize, Deserialize)]
pub struct Grant {
    pub provider: String,
    pub endpoint: Offer,
    pub rejected: Map<String, String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Binding {
    pub install: String,
    pub site: String,
    pub op: String,
    pub decode: Op,
    pub implementation: String,
    pub unit: Unit,
    pub read: Vec<u8>,
    pub destination: u8,
    pub schedule: String,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Plan {
    pub host: Host,
    pub packages: Map<String, String>,
    pub services: Map<String, Grant>,
    pub slots: Map<String, Binding>,
}

fn check_reserved(i: &Input, host: &Host) -> Result<()> {
    // The host publishes reserved instruction cubes as a Syl map. Accept
    // only this restricted ABI and fail closed on other guard expressions.
    let (file, signature, prefix, owner) = match host {
        Host::V0 => (
            "cores/inorder/prefix.syl",
            "map simple(i: UInt<32>) -> Bit =",
            "((i and 0x",
            "V0 ALU",
        ),
        Host::P0 => (
            "cores/ooo/base.syl",
            "map p_base(w: UInt<32>) -> Bit =",
            "((w and 0x",
            "P0",
        ),
        Host::Dma => return Ok(()),
    };
    let src = i
        .sources
        .get(file)
        .with_context(|| format!("missing reserved decoder {file}"))?;
    let mut lines = src
        .lines()
        .enumerate()
        .map(|(index, line)| (index + 1, line.split("//").next().unwrap().trim()))
        .filter(|(_, line)| !line.is_empty());
    ensure!(
        lines.any(|(_, line)| line == signature),
        "invalid {file} map signature"
    );
    let mut cubes = 0;
    for (row, line) in lines {
        let (mask, value) = line
            .strip_suffix(" or")
            .unwrap_or(line)
            .strip_prefix(prefix)
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.split_once(") eq 0x"))
            .with_context(|| format!("{file}:{row}: unsupported reserved decoder expression"))?;
        let mask = u32::from_str_radix(mask, 16)?;
        let value = u32::from_str_radix(value, 16)?;
        for (id, op) in &i.spec.ops {
            ensure!(
                (op.value ^ value) & op.mask & mask != 0,
                "{}: overlapping decode {id} with reserved {owner} operation at {file}:{row}",
                i.at(id)
            );
        }
        cubes += 1;
    }
    ensure!(cubes > 0, "empty {owner} reserved decoder");
    Ok(())
}

fn check_declarations(i: &Input, host: &Host) -> Result<()> {
    check_reserved(i, host)?;
    let s = &i.spec;
    ensure!(
        s.ops.len() <= 512 && s.installs.len() <= 512,
        "{}: too many endpoints",
        i.at("@host")
    );
    for (id, op) in &s.ops {
        ensure!(op.value & !op.mask == 0, "{}: bits outside mask", i.at(id));
        for (other, b) in s.ops.range(..id.clone()) {
            ensure!(
                (op.value ^ b.value) & op.mask & b.mask != 0,
                "{}: overlapping decode {id} and {other} at {}",
                i.at(id),
                i.at(other)
            );
        }
        ensure!(
            s.installs.values().any(|x| x.op == *id),
            "{}: missing installation for {id}, required by {}",
            i.at("@host"),
            i.at(id)
        );
    }
    for (id, offer) in &s.offers {
        let valid = match (host, offer.role.as_str(), offer.sharing.as_str()) {
            (Host::Dma, "memory", "round" | "fixed") => offer.capacity == 1 && offer.latency > 0,
            (Host::V0, "read", "exclusive") => offer.capacity <= 4 && offer.latency <= 1,
            (Host::P0, "read", "exclusive") => offer.capacity <= 2 && offer.latency <= 1,
            (Host::V0 | Host::P0, "write", "queue") => offer.capacity <= 1 && offer.latency == 0,
            _ => false,
        };
        ensure!(
            valid,
            "{}: incompatible offer {offer:?} for {host:?} at {}",
            i.at(id),
            i.at("@host")
        );
    }
    for key in s.after.keys() {
        let mut seen = Set::new();
        let mut cursor = key;
        while let Some(prev) = s.after.get(cursor) {
            ensure!(
                seen.insert(cursor),
                "{}: dependency cycle from {} via {prev} at {}",
                i.at(cursor),
                i.at(key),
                i.at(prev)
            );
            cursor = prev;
        }
    }
    for (a, b) in &s.after {
        ensure!(
            s.offers.get(a).is_some_and(|o| o.role == "write")
                && s.offers.get(b).is_some_and(|o| o.role == "read"),
            "{}: only write after read is available at {} (dependency {})",
            i.at(a),
            i.at("@host"),
            i.at(b)
        );
    }
    Ok(())
}

fn collect(i: &Input, host: &Host) -> Result<Map<String, Binding>> {
    let s = &i.spec;
    let mut slots: Map<String, Binding> = Map::new();
    for (id, install) in &s.installs {
        let at = i.at(id);
        let Some(op) = s.ops.get(&install.op) else {
            bail!("{at}: {} is not an operation", install.op)
        };
        let Some(unit) = s.units.get(&install.unit) else {
            bail!("{at}: {} is not an implementation", install.unit)
        };
        let site = &install.slot;
        if let Some(b) = slots.values().find(|b| b.op == install.op) {
            ensure!(
                b.unit.protocol == unit.protocol
                    && (matches!(unit.protocol, Protocol::Client | Protocol::Map)),
                "{at}: incompatible duplicate operation {} at {}",
                install.op,
                i.at(&b.install)
            );
        }
        // Combinational implementations can share one selector because the
        // decode pass proved them disjoint. Stateful protocols own a slot.
        let shared = *host == Host::V0 && unit.protocol == Protocol::Map;
        if let Some(previous) = slots
            .values()
            .find(|b| b.site == *site && (!shared || b.op == install.op))
        {
            bail!(
                "{at}: occupied endpoint {site}, already used by {} at {}",
                previous.install,
                i.at(&previous.install)
            );
        }
        let key = if slots.contains_key(site) {
            format!("{site}@{}", install.op)
        } else {
            site.clone()
        };
        let valid = match (host, site.as_str(), unit.protocol) {
            (Host::Dma, _, Protocol::Client) => site
                .strip_prefix("channel")
                .and_then(|v| v.parse::<u8>().ok())
                .is_some(),
            (Host::V0 | Host::P0, "early0", Protocol::Map)
            | (Host::V0 | Host::P0, "early1", Protocol::Map) => true,
            (Host::V0 | Host::P0, "cmd0" | "cmd1", Protocol::Commit) => true,
            (Host::V0 | Host::P0, "pipe", Protocol::Pipe) => matches!(unit.latency, 1 | 3 | 6),
            (Host::V0 | Host::P0, "iter", Protocol::Freeze) => true,
            _ => false,
        };
        let contract = match unit.protocol {
            Protocol::Client => (0, "memory"),
            Protocol::Commit => (2, "command"),
            _ => (2, "gpr"),
        };
        ensure!(
            valid
                && (op.operands, op.effect.as_str()) == contract
                && (unit.protocol == Protocol::Pipe || unit.latency == 0),
            "{at}: incompatible {site} request for {} at {}, {:?} declared at {}",
            install.op,
            i.at(&install.op),
            unit.protocol,
            i.at(&install.unit)
        );
        let Some((module, _)) = unit.circuit.rsplit_once('.') else {
            bail!("{}: expected qualified Syl path", i.at(&install.unit))
        };
        ensure!(
            i.sources
                .contains_key(&format!("{}.syl", module.replace('.', "/"))),
            "{at}: {} has no declared source at {}",
            unit.circuit,
            i.at(&install.unit)
        );
        // Each issue lane supplies two distinct values. Instructions in the same lane
        // are mutually exclusive, so use the same port for the same operand index.
        let lane = u8::from(site == "early1" && *host == Host::V0);
        let read = (0..op.operands).map(|n| lane * 2 + n).collect();
        slots.insert(
            key,
            Binding {
                site: site.clone(),
                install: id.clone(),
                op: install.op.clone(),
                decode: op.clone(),
                implementation: install.unit.clone(),
                unit: unit.clone(),
                read,
                destination: 0,
                schedule: String::new(),
            },
        );
    }
    if *host == Host::Dma {
        ensure!(
            (1..=255).contains(&slots.len()),
            "{}: expected 1..255 clients",
            i.at("@host")
        );
        for n in 0..slots.len() {
            ensure!(
                slots.contains_key(&format!("channel{n}")),
                "{}: missing channel{n}",
                i.at("@host")
            );
        }
        ensure!(
            slots
                .values()
                .all(|b| b.unit.circuit == slots["channel0"].unit.circuit && b.unit.wait),
            "{}: uniform backpressurable fabric required",
            i.at("@host")
        );
    } else {
        ensure!(
            slots.contains_key("pipe"),
            "{}: no pipeline provider",
            i.at("@host")
        );
    }
    Ok(slots)
}

fn allocate(i: &Input, requests: &Map<String, Binding>, role: &str, needed: u8) -> Result<Grant> {
    let mut rejected = Map::new();
    let mut viable = Map::<u8, Vec<&String>>::new();
    for (id, o) in &i.spec.offers {
        if o.role != role {
            continue;
        }
        let reason = if o.domain != "sync" {
            "clock crossing requires bridge".to_string()
        } else if o.capacity < needed {
            format!("{} ports, need {needed}", o.capacity)
        } else {
            viable.entry(o.priority).or_default().push(id);
            continue;
        };
        rejected.insert(id.clone(), format!("{}: {reason}", id));
    }
    let Some((rank, best)) = viable.first_key_value() else {
        let requests = requests
            .values()
            .map(|b| format!("{} at {}", b.install, i.at(&b.install)))
            .collect::<Vec<_>>();
        let offers = rejected
            .iter()
            .map(|(id, why)| format!("{why} at {}", i.at(id)))
            .collect::<Vec<_>>();
        bail!(
            "{}: no viable {role} provider for {requests:?}, rejected {offers:?}",
            i.at("@host")
        );
    };
    if best.len() > 1 {
        bail!(
            "{}: ambiguous {role} priority {rank}, equal candidate {}",
            i.at(best[0]),
            i.at(best[1])
        )
    }
    for (worse, names) in viable.iter().skip(1) {
        for name in names {
            rejected.insert(
                name.to_string(),
                format!("priority {worse} loses to {rank}"),
            );
        }
    }
    let id = best[0];
    let offer = &i.spec.offers[id];
    if role == "write" {
        let rigid = requests
            .values()
            .filter(|b| !b.unit.wait)
            .collect::<Vec<_>>();
        if rigid.len() > usize::from(offer.capacity) {
            let describe = |b: &Binding| {
                format!(
                    "{} at {} ({})",
                    b.install,
                    i.at(&b.install),
                    i.at(&b.implementation)
                )
            };
            bail!(
                "{}: unstallable W0 conflict between {} and {}",
                i.at(id),
                describe(rigid[0]),
                describe(rigid[1])
            );
        }
        ensure!(
            rigid.is_empty(),
            "{}: queued writeback needs a holding endpoint at {}",
            i.at(id),
            i.at(&rigid[0].implementation)
        );
    }
    Ok(Grant {
        provider: id.clone(),
        endpoint: offer.clone(),
        rejected,
    })
}

pub fn derive(i: &Input) -> Result<Plan> {
    let host = i.spec.host.as_ref().unwrap();
    check_declarations(i, host)?;
    let mut slots = collect(i, host)?;
    let mut services = Map::new();
    if *host == Host::Dma {
        let ram = allocate(i, &slots, "memory", 1)?;
        for b in slots.values_mut() {
            b.schedule = format!(
                "{} arbitration, read response >= {} cycles, wait for write ack",
                ram.endpoint.sharing, ram.endpoint.latency
            );
        }
        services.insert("memory".to_owned(), ram);
    } else {
        let reads = slots
            .values()
            .flat_map(|b| &b.read)
            .max()
            .copied()
            .unwrap_or_default()
            + 1;
        // Native ALU slots consume read service even without any installed maps.
        let minimum = if *host == Host::V0 { 4 } else { 2 };
        let rf = allocate(i, &slots, "read", reads.max(minimum))?;
        let wb = allocate(i, &slots, "write", 1)?;
        for b in slots.values_mut() {
            let point = match b.unit.protocol {
                Protocol::Map => "end of execute".to_owned(),
                Protocol::Pipe => format!("after {} advancing edges", b.unit.latency),
                Protocol::Freeze => "on iterative completion".to_owned(),
                Protocol::Commit => "after irrevocable permission and response".to_owned(),
                Protocol::Client => unreachable!(),
            };
            let route = if *host == Host::P0 {
                "IQ wakeup"
            } else {
                "forward or stall"
            };
            b.schedule = format!(
                "read +{}, {point}, {route} on valid token, queued W0",
                rf.endpoint.latency
            );
        }
        services.insert("read".into(), rf);
        services.insert("write".into(), wb);
    }
    let p = Plan {
        host: host.clone(),
        packages: i.spec.packages.clone(),
        services,
        slots,
    };
    if *host == Host::P0 {
        crate::p0::validate(i, &p)?
    }
    Ok(p)
}
