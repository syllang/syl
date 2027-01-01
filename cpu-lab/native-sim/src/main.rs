//! Online SystemCore board. All CPU and MMU state transitions belong to syl_sim.
mod device;
mod events;
mod frontend;
mod plan;
#[cfg(test)]
mod batch_test;

use device::{BASE, Board};
use events::{Counts, Events, First};
use frontend::Ports;
use plan::Plan;
use serde::Serialize;
use serde_json::json;
use std::{env, fs, ops::Range, path::PathBuf, time::Instant};
use syl_sim::JitStepper;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Options {
    lab: PathBuf,
    cache: bool,
    phase: String,
    plan: Plan,
    images: PathBuf,
    out: PathBuf,
    limit: u64,
    mode: String,
    raw: Range<u64>,
    bytewise: bool,
    profile: bool,
    restart: bool,
    batch_mode: String,
    batch_cap_raw: String,
    batch_cap: u64,
}

impl Options {
    fn parse() -> Result<Self> {
        let args: Vec<_> = env::args().collect();
        if !matches!(args.len(), 8 | 10)
            || !matches!(args[7].as_str(), "hot" | "detail")
            || (args.len() == 10 && args[7] != "detail")
        {
            return Err("usage: syl-linux-board CPU_LAB true|false full|requests IMAGES OUT LIMIT hot|detail [RAW_START RAW_END]".into());
        }
        let limit = args[6].parse()?;
        let raw = if args.len() == 10 {
            args[8].parse()?..args[9].parse()?
        } else {
            0..0
        };
        if limit == 0 || (args.len() == 10 && raw.start >= raw.end) {
            return Err("invalid cycle bound".into());
        }
        let var = |key: &str| -> Result<String> {
            match env::var(key) {
                Ok(value) => Ok(value),
                Err(env::VarError::NotPresent) => Ok(String::new()),
                Err(e) => Err(e.into()),
            }
        };
        let flag = |key: &str| -> Result<bool> {
            match var(key)?.as_str() {
                "" | "0" => Ok(false),
                "1" => Ok(true),
                _ => Err(format!("invalid {key}").into()),
            }
        };
        let profile = flag("SYL_BOARD_PROFILE")?;
        let plan = Plan::parse(&args[3], &var("SYL_BOARD_OPT")?, profile)?;
        let restart = flag("SYL_BOARD_RESTART")?;
        if restart && args[7] != "hot" {
            return Err("restart requires hot mode".into());
        }
        Ok(Self {
            lab: PathBuf::from(&args[1]),
            cache: args[2].parse()?,
            phase: args[3].clone(),
            images: PathBuf::from(&args[4]),
            out: PathBuf::from(&args[5]),
            limit,
            mode: args[7].clone(),
            raw,
            bytewise: match var("SYL_BOARD_DEVICE")?.as_str() {
                "" | "direct" => false,
                "byte" => true,
                _ => return Err("invalid SYL_BOARD_DEVICE".into()),
            },
            profile,
            plan,
            restart,
            batch_mode: var("SYL_BOARD_BATCH")?,
            batch_cap_raw: var("SYL_BOARD_BATCH_CAP")?,
            batch_cap: 65536,
        })
    }
}

#[derive(Default, Serialize)]
struct Profile {
    drive_ns: u64,
    requests_ns: u64,
    response_ns: u64,
    settle_ns: u64,
    device_ns: u64,
    observe_ns: u64,
    commit_ns: u64,
}

#[derive(Serialize)]
struct Run {
    #[serde(flatten)]
    counts: Counts,
    cycles: u64,
    jit_edges: u64,
    arithmetic_counts: [u64; 4],
    pending_counts: [u64; 6],
    reuse_hits: u64,
    reuse_fallbacks: u64,
    first_ns: u64,
    hot_ns: u64,
    pc: u64,
    compare: u64,
    finished: bool,
    shutdown: u32,
    profile: Option<Profile>,
    #[serde(skip)]
    uart: Vec<u8>,
}

fn run<const PROFILE: bool, const DETAIL: bool>(
    opts: &Options,
    s: &mut JitStepper,
    p: &Ports,
    mut events: Events,
) -> Result<Run> {
    let mut board = Board::load(&opts.images, opts.bytewise)?;
    let is_aot = s.backend() == "cpu-aot";
    s.drive(p.boot, BASE)?;
    s.drive(p.mem_ready, 1)?;
    s.drive(p.mem_retry, 0)?;
    s.drive(p.mem_error, 0)?;
    s.drive(p.mem_rdata, 0)?;
    let mut cur_mem_error = false;
    let mut cur_mem_rdata = 0u64;
    let requests = opts.phase == "requests";
    let mut cur_ticks = 0u64;
    let mut cur_irq = 0u64;
    let mut tick_count = 0u64;
    let mut subtick = 0u8;
    let mut first_ns = 0;
    let mut profile = Profile::default();
    let start = Instant::now();
    let mut mark = start;
    macro_rules! charge {
        ($name:ident) => {
            if PROFILE {
                let now = Instant::now();
                profile.$name += (now - mark).as_nanos() as u64;
                mark = now;
            }
        };
    }
    let mut cycle = 0u64;
    while cycle < opts.limit && board.shutdown.is_none() {
        #[cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
        if !PROFILE && s.has_aot_batch() && cycle >= 4 {
            use syl_sim::{AotBatchExitV1, AotBatchTotalsV1};
            let budget = (opts.limit - cycle)
                .min(65536 - (cycle & 65535))
                .min(opts.batch_cap);
            let mut totals = AotBatchTotalsV1 {
                checksum: events.counts.checksum,
                bus: events.counts.bus,
                writes: events.counts.writes,
                retired: events.counts.retired,
                traps: events.counts.traps,
                first_retire: std::array::from_fn(|k| {
                    events.counts.first_retire[k]
                        .as_ref()
                        .map(|f| (f.cycle, f.pc, f.insn))
                }),
            };
            let compare = board.compare;
            let progress = if DETAIL {
                let mut observer = |w: &[u64], save: bool| -> std::io::Result<()> {
                    match w.len() {
                        4 => events.event::<4>(w.try_into().unwrap(), save),
                        7 => events.event::<7>(w.try_into().unwrap(), save),
                        8 => events.event::<8>(w.try_into().unwrap(), save),
                        _ => Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "unexpected batch event length",
                        )),
                    }
                };
                s.run_batch_v1(
                    board.ram_mut(),
                    &mut totals,
                    compare,
                    budget,
                    Some(&mut observer),
                )?
            } else {
                s.run_batch_v1(board.ram_mut(), &mut totals, compare, budget, None)?
            };
            if DETAIL && events.counts.checksum != totals.checksum {
                return Err("Rust event digest differs from C batch kernel".into());
            }
            cycle = cycle
                .checked_add(progress.done)
                .ok_or("cycle overflow in batch progress")?;
            if s.cycle() != cycle {
                return Err("edge count mismatch after batch".into());
            }
            events.counts.checksum = totals.checksum;
            events.counts.bus = totals.bus;
            events.counts.writes = totals.writes;
            events.counts.retired = totals.retired;
            events.counts.traps = totals.traps;
            for (dst, src) in events
                .counts
                .first_retire
                .iter_mut()
                .zip(totals.first_retire)
            {
                if let Some((fc, pc, insn)) = src {
                    *dst = Some(First {
                        cycle: fc,
                        pc,
                        insn,
                    });
                }
            }
            cur_ticks = progress.last_ticks;
            cur_irq = progress.last_irq;
            cur_mem_rdata = progress.last_rdata;
            cur_mem_error = progress.last_error;
            tick_count = cycle / 10;
            subtick = (cycle % 10) as u8;
            match progress.exit {
                AotBatchExitV1::Budget | AotBatchExitV1::Chunk => {
                    debug_assert_eq!(progress.done, budget);
                    continue;
                }
                AotBatchExitV1::SlowBefore => {
                    debug_assert!(progress.done < budget);
                }
                AotBatchExitV1::RequestChanged { before, after } => {
                    return Err(format!(
                        "cycle {cycle}: request changed after response: {before:?} -> {after:?}"
                    )
                    .into());
                }
                AotBatchExitV1::AssertionFailed { cycle: edge, id } => {
                    return Err(format!("assertion {id:?} failed on rising edge {edge}").into());
                }
            }
        }
        let reset = cycle < 4;
        let ticks = tick_count;
        let irq = if ticks >= board.compare { 128 } else { 0 };
        let timer_changed = if cycle == 0 {
            s.drive(p.rst, 1)?;
            s.drive(p.ticks, ticks)?;
            s.drive(p.irq, irq)?;
            cur_ticks = ticks;
            cur_irq = irq;
            true
        } else {
            if cycle == 4 {
                s.drive(p.rst, 0)?;
            }
            let ticks_changed = ticks != cur_ticks;
            let irq_changed = irq != cur_irq;
            if ticks_changed {
                s.drive(p.ticks, ticks)?;
                cur_ticks = ticks;
            }
            if irq_changed {
                s.drive(p.irq, irq)?;
                cur_irq = irq;
            }
            ticks_changed || irq_changed
        };
        charge!(drive_ns);
        s.settle_requests();
        charge!(requests_ns);

        // Idle cycles retain the previous driven response exactly as in V2.
        let mut resp_changed = false;
        let response = if !reset && let Some(a) = p.request(s)? {
            let (value, error) = board.respond(a, ticks);
            if error != cur_mem_error {
                s.drive(p.mem_error, error.into())?;
                cur_mem_error = error;
                resp_changed = true;
            }
            if value != cur_mem_rdata {
                s.drive(p.mem_rdata, value)?;
                cur_mem_rdata = value;
                resp_changed = true;
            }
            Some((a, value, error))
        } else {
            None
        };
        charge!(response_ns);
        // Full mode already settled all outputs when idle, and in cpu-aot also
        // when the response matches the already-settled plane inputs.
        let need_settle = requests || (response.is_some() && (resp_changed || !is_aot));
        if need_settle {
            s.settle();
        }
        charge!(settle_ns);
        if let Some((a, _, error)) = response {
            if need_settle {
                let after = p.request(s)?;
                if after != Some(a) {
                    return Err(format!(
                        "cycle {cycle}: request changed after response: {a:?} -> {after:?}"
                    )
                    .into());
                }
            }
            if !error && a.store {
                board.commit(a);
                events.counts.writes += 1;
            }
        }
        charge!(device_ns);

        if timer_changed {
            events.event_mode::<DETAIL, 4>([cycle, 4, ticks, irq], false)?;
        }
        if let Some((a, value, error)) = response {
            events.counts.bus += 1;
            events.event_mode::<DETAIL, 8>(
                [
                    cycle,
                    1,
                    a.addr,
                    a.bytes as u64,
                    a.store.into(),
                    a.data,
                    value,
                    error.into(),
                ],
                DETAIL && (!a.dram() || error),
            )?;
        }
        if !reset && s.read(p.retire)? != 0 {
            events.counts.retired += 1;
            let (pc, mode, insn) = (s.read(p.pc)?, s.read(p.mode)?, s.read(p.insn)?);
            let first = &mut events.counts.first_retire[mode as usize];
            let save =
                DETAIL && (first.is_none() || events.counts.retired.is_multiple_of(1_000_000));
            first.get_or_insert(First { cycle, pc, insn });
            events.event_mode::<DETAIL, 7>(
                [cycle, 2, pc, mode, insn, s.read(p.rd)?, s.read(p.data)?],
                save,
            )?;
        }
        if !reset && s.read(p.trap)? != 0 {
            events.counts.traps += 1;
            events.event_mode::<DETAIL, 9>(
                [
                    cycle,
                    3,
                    s.read(p.pc)?,
                    s.read(p.mode)?,
                    s.read(p.reason)?,
                    s.read(p.target)?,
                    s.read(p.badaddr)?,
                    s.read(p.satp)?,
                    s.read(p.status)?,
                ],
                true,
            )?;
        }
        charge!(observe_ns);
        s.commit()?;
        if cycle == 0 {
            first_ns = start.elapsed().as_nanos() as u64;
        }
        if let Some((edge, id)) = s.failure() {
            return Err(format!("assertion {id:?} failed on rising edge {edge}").into());
        }
        cycle += 1;
        subtick += 1;
        if subtick == 10 {
            subtick = 0;
            tick_count += 1;
        }
        charge!(commit_ns);
    }
    let hot_ns = start.elapsed().as_nanos() as u64;
    if cycle != s.cycle() {
        return Err("edge count mismatch".into());
    }
    // Exclude the post-timing PC sample from dynamic execution counts.
    let arithmetic_counts = s.arithmetic_counts();
    let pending_counts = s.pending_counts();
    let (reuse_hits, reuse_fallbacks) = s.reuse_counts();
    s.settle();
    Ok(Run {
        arithmetic_counts,
        pending_counts,
        reuse_hits,
        reuse_fallbacks,
        counts: events.finish(cycle)?,
        cycles: cycle,
        jit_edges: s.cycle(),
        first_ns,
        hot_ns,
        pc: s.read(p.pc)?,
        compare: board.compare,
        finished: board.shutdown.is_some(),
        shutdown: board.shutdown.unwrap_or(0),
        profile: PROFILE.then_some(profile),
        uart: board.uart,
    })
}

fn main() -> Result<()> {
    let mut opts = Options::parse()?;
    let cache = std::env::var_os("SYL_BOARD_AOT_DIR").map(std::path::PathBuf::from);
    if cache.as_ref().is_some_and(|p| p.as_os_str().is_empty()) {
        return Err("empty SYL_BOARD_AOT_DIR".into());
    }
    let (use_batch, batch_cap) = opts.plan.parse_batch(
        &opts.batch_mode,
        &opts.batch_cap_raw,
        &opts.phase,
        opts.bytewise,
        opts.profile,
        cache.is_some(),
    )?;
    opts.batch_cap = batch_cap;
    fs::create_dir_all(&opts.out)?;
    let summary = opts.out.join("summary.json");
    if summary.try_exists()? {
        fs::remove_file(&summary)?;
    }
    let start = Instant::now();
    let design = frontend::load(&opts.lab, opts.cache)?;
    let ports = Ports::bind(&design)?;
    let engine = if cache.is_some() {
        "cpu-aot"
    } else {
        "cpu-jit"
    };
    let jit = Instant::now();
    let mut s = ports
        .compile(&design, &opts.plan, cache.as_deref(), use_batch)
        .map_err(|e| format!("forced {engine} (no fallback): {e}"))?;
    let jit_ns = jit.elapsed().as_nanos() as u64;
    let frontend_ns = (jit - start).as_nanos() as u64;
    if s.backend() != engine {
        return Err(format!("unexpected engine {}", s.backend()).into());
    }
    let warmup = if opts.restart {
        let result = run::<false, false>(&opts, &mut s, &ports, Events::default())?;
        s.restart();
        Some(result)
    } else {
        None
    };
    let detail = opts.mode == "detail";
    let events = if detail {
        Events::detail(&opts.out, opts.raw.clone())?
    } else {
        Events::default()
    };
    let result = match (opts.profile, detail) {
        (true, true) => run::<true, true>(&opts, &mut s, &ports, events)?,
        (true, false) => run::<true, false>(&opts, &mut s, &ports, events)?,
        (false, true) => run::<false, true>(&opts, &mut s, &ports, events)?,
        (false, false) => run::<false, false>(&opts, &mut s, &ports, events)?,
    };
    if let Some(w) = &warmup
        && (w.counts != result.counts
            || w.cycles != result.cycles
            || w.pc != result.pc
            || w.compare != result.compare
            || w.uart != result.uart
            || w.finished != result.finished
            || w.shutdown != result.shutdown)
    {
        return Err("restart diverged from initial execution".into());
    }
    let mut report = json!({
        "engine":s.backend(),"fallback":null,"cache":opts.cache,"phase":opts.phase,"opt":opts.plan.flags,
        "request_plan":opts.plan.request_plan,
        "code_bytes":s.code_bytes(),"frontend_ns":frontend_ns,"jit_ns":jit_ns,
        "compile_ns":frontend_ns+jit_ns,"mode":opts.mode,"raw_start":opts.raw.start,"raw_end":opts.raw.end,
        "threads":1,"init":"zero","assertions":true,"restart":opts.restart,
        "warmup_ns":warmup.map_or(0,|w|w.hot_ns),"device":if opts.bytewise {"byte"}else{"direct"}
    });
    if cache.is_some() {
        report["aot_ns"] = report["jit_ns"].take();
        report["jit_ns"] = json!(0);
        report["aot_edges"] = json!(result.jit_edges);
    }
    report
        .as_object_mut()
        .unwrap()
        .extend(serde_json::to_value(&result)?.as_object().unwrap().clone());
    fs::write(opts.out.join("uart.bin"), &result.uart)?;
    fs::write(summary, serde_json::to_vec_pretty(&report)?)?;
    if result.finished && result.shutdown != 0x5555 {
        return Err(format!("unexpected shutdown {:#x}", result.shutdown).into());
    }
    Ok(())
}
