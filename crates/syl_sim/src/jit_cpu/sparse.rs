//! Incremental host-driven settle. Only pure combinational operations enter
//! this path. The edge function remains responsible for RAM writes, assertion
//! ordering and (when necessary) recomputation with the clock high.
mod pending;
mod plan;
#[cfg(test)]
mod tests;

use super::*;
use crate::fast_cpu::kernel::FastOp as Op;
use cranelift_module::FuncId;
use plan::Boundary;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct Config {
    target: usize,
    always_below: usize,
    bits: bool,
    profile: bool,
}

pub(super) fn emit_sparse(
    module: &mut JITModule,
    bytes: &mut usize,
    p: &FastProgram,
    outputs: &[u64],
    options: JitStepOptions,
) -> Result<(FuncId, usize), RuntimeError> {
    let config = Config {
        target: 64,
        always_below: 0,
        bits: options.bits,
        profile: false,
    };
    emit(module, bytes, &p.comb, outputs, options, config)
}

/// Return request entry, full entry and the combined zero-initialized tail.
/// Both entry points use the same edge live-ins and published word layout.
pub(super) fn emit_pending(
    module: &mut JITModule,
    bytes: &mut usize,
    p: &FastProgram,
    outputs: &[u64],
    requests: &[u64],
    options: JitStepOptions,
) -> Result<(FuncId, FuncId, usize), RuntimeError> {
    if requests.len() != outputs.len()
        || requests.iter().zip(outputs).any(|(&r, &out)| r & !out != 0)
    {
        return Err(invalid("pending request words must be published outputs"));
    }
    let config = Config {
        target: 64,
        always_below: 0,
        bits: options.bits,
        profile: false,
    };
    let plan = plan::build(&p.comb, outputs, config)?;
    let (request, full, end) = pending::schedules(&plan, requests, options.count_pending)?;
    let mut compile = |schedule: &pending::Schedule| {
        emit_phase(
            module,
            bytes,
            &plan,
            outputs.len(),
            options,
            false,
            Some(schedule),
        )
    };
    Ok((compile(&request)?, compile(&full)?, end - outputs.len()))
}

fn load(f: &mut Frame, slot: usize) -> Value {
    f.b.ins()
        .load(I64, MemFlags::trusted(), f.plane, offset(slot))
}

// First combine deltas sharing the same fanout. Then emit at most one
// read/modify/write per destination bitmap word for the entire producer.
#[derive(Default)]
struct Wakeups(BTreeMap<(usize, u64), Value>);

impl Wakeups {
    fn compare(&mut self, f: &mut Frame, boundary: &Boundary, current: Value) {
        if boundary.users.is_empty() {
            return;
        }
        let old = load(f, boundary.storage);
        let change = f.b.ins().bxor(current, old);
        for (&(word, mask), &users) in &boundary.users {
            let changed = f.b.ins().band_imm(change, mask as i64);
            self.0
                .entry((word, users))
                .and_modify(|delta| *delta = f.b.ins().bor(*delta, changed))
                .or_insert(changed);
        }
    }

    fn flush(self, f: &mut Frame, dirty: usize, zero: Value, profile: bool) -> Value {
        let mut words = BTreeMap::new();
        let mut active = zero;
        for ((word, users), change) in self.0 {
            let users = f.imm(users);
            let flags = f.b.ins().select(change, users, zero);
            if profile {
                active = f.b.ins().bor(active, flags);
            }
            let bitmap = words
                .entry(dirty + word)
                .or_insert_with(|| load(f, dirty + word));
            *bitmap = f.b.ins().bor(*bitmap, flags);
        }
        for (word, flags) in words {
            f.store(word, flags);
        }
        active
    }
}

fn emit(
    module: &mut JITModule,
    bytes: &mut usize,
    ops: &[Op],
    outputs: &[u64],
    options: JitStepOptions,
    config: Config,
) -> Result<(FuncId, usize), RuntimeError> {
    let plan = plan::build(ops, outputs, config)?;
    let end = plan.ready + 1 + if config.profile { 2 } else { 0 };
    if end > i32::MAX as usize / 8 {
        return Err(invalid("sparse counters exceed native displacement"));
    }
    let id = emit_phase(
        module,
        bytes,
        &plan,
        outputs.len(),
        options,
        config.profile,
        None,
    )?;
    Ok((id, end - outputs.len()))
}

fn emit_phase(
    module: &mut JITModule,
    bytes: &mut usize,
    plan: &plan::Plan,
    slots: usize,
    options: JitStepOptions,
    profile: bool,
    schedule: Option<&pending::Schedule>,
) -> Result<FuncId, RuntimeError> {
    let mut ctx = module.make_context();
    ctx.func.signature = module.make_signature();
    ctx.func.signature.params.push(AbiParam::new(I64));
    ctx.func.signature.returns.push(AbiParam::new(I64));
    let id = module
        .declare_anonymous_function(&ctx.func.signature)
        .map_err(invalid)?;
    let mut context = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut context);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let plane = b.block_params(entry)[0];
    let zero = b.ins().iconst(I64, 0);
    let failed = b.ins().iconst(I64, -1);
    let mut frame = Frame {
        b: &mut b,
        plane,
        values: vec![zero; slots],
        failed,
    };
    let ready = load(&mut frame, plan.ready);
    if let Some(schedule) = schedule {
        // An edge leaves the cache intact. Only construction or restart
        // requires initializing the complete bitmap, even for a first request.
        let init = frame.b.create_block();
        let resume = frame.b.create_block();
        frame.b.ins().brif(ready, resume, &[], init, &[]);
        frame.b.switch_to_block(init);
        frame.store(plan.ready, failed);
        for slot in plan.dirty..plan.ready {
            frame.store(slot, failed);
        }
        schedule.record_sizes(&mut frame);
        frame.b.ins().jump(resume, &[]);
        frame.b.switch_to_block(resume);
    } else {
        let initial = frame.b.ins().bnot(ready);
        frame.store(plan.ready, failed);
        for slot in plan.dirty..plan.ready {
            frame.store(slot, initial);
        }
    }
    let mut roots = Wakeups::default();
    for (&slot, root) in &plan.roots {
        if !root.users.is_empty() {
            let value = load(&mut frame, slot);
            roots.compare(&mut frame, root, value);
            frame.store(root.storage, value);
        }
    }
    roots.flush(&mut frame, plan.dirty, zero, false);
    let mut live = vec![0; slots];
    for (word, chunk) in plan.groups.chunks(64).enumerate() {
        let served = schedule.map_or(u64::MAX, |s| s.served[word]);
        if served == 0 {
            continue;
        }
        // No back edges. A clean word cannot awaken itself unless it has an
        // unconditional producer such as an indexed RAM read.
        let after = frame.b.create_block();
        if !chunk
            .iter()
            .enumerate()
            .any(|(bit, g)| g.mandatory && served & (1 << bit) != 0)
        {
            let scan = frame.b.create_block();
            let flags = load(&mut frame, plan.dirty + word);
            let flags = if served == u64::MAX {
                flags
            } else {
                frame.b.ins().band_imm(flags, served as i64)
            };
            frame.b.ins().brif(flags, scan, &[], after, &[]);
            frame.b.switch_to_block(scan);
        }
        for (bit, group) in chunk.iter().enumerate() {
            if served & (1 << bit) == 0 {
                continue;
            }
            let next = frame.b.create_block();
            if !group.mandatory {
                let run = frame.b.create_block();
                let flags = load(&mut frame, plan.dirty + word);
                let active = frame.b.ins().band_imm(flags, 1i64 << bit);
                frame.b.ins().brif(active, run, &[], next, &[]);
                frame.b.switch_to_block(run);
            }
            if let Some(schedule) = schedule {
                schedule.record_run(&mut frame, word, bit);
            }
            let ops = &plan.ops[group.range.clone()];
            // An omitted input has no observable bits. Never carry an SSA
            // value defined inside another group's conditional block.
            for s in ops.iter().flat_map(|op| op.operands()).flatten() {
                frame.values[s] = zero;
            }
            for &(slot, storage) in &group.loads {
                let value = load(&mut frame, storage);
                frame.values[slot] = value;
            }
            for (&slot, boundary) in &group.stores {
                live[slot] = boundary.live;
            }
            step::execute(&mut frame, ops, &live, options);
            let mut wakeups = Wakeups::default();
            for (&slot, boundary) in &group.stores {
                let value = frame.read(slot);
                wakeups.compare(&mut frame, boundary, value);
                frame.store(boundary.storage, value);
                live[slot] = 0;
            }
            let changed = wakeups.flush(&mut frame, plan.dirty, zero, profile);
            if profile {
                let count = load(&mut frame, plan.ready + 1);
                let count = frame.b.ins().iadd_imm(count, 1);
                frame.store(plan.ready + 1, count);
                let count = load(&mut frame, plan.ready + 2);
                let increment = frame.b.ins().iadd_imm(count, 1);
                let count = frame.b.ins().select(changed, increment, count);
                frame.store(plan.ready + 2, count);
            }
            frame.b.ins().jump(next, &[]);
            frame.b.switch_to_block(next);
        }
        frame.b.ins().jump(after, &[]);
        frame.b.switch_to_block(after);
        if let Some(schedule) = schedule {
            schedule.finish_word(&mut frame, plan.dirty, word, zero);
        }
    }
    frame.b.ins().return_(&[failed]);
    b.seal_all_blocks();
    b.finalize();
    module.define_function(id, &mut ctx).map_err(invalid)?;
    *bytes += ctx.compiled_code().unwrap().code_buffer().len();
    Ok(id)
}
