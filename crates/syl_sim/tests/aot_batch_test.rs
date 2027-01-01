#![cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
#[allow(dead_code)]
#[path = "../examples/bench_cpu_2d/workload.rs"]
mod workload;

use std::{fs, io, os::unix::fs::PermissionsExt};
use syl_sim::{
    AotBatchBindingV1, AotBatchExitV1, AotBatchTotalsV1, JitStepper, SimDesign,
};

const DRAM_BASE: u64 = 0x8000_0000;
const DRAM_LEN: usize = 4096;
const MMIO_ADDR: u64 = 0x1000_0000;

fn mini_batch_cpu_source(with_assert_fail_at: Option<u64>, bad_feedback: bool) -> String {
    let mut s = String::from(
        "cell MiniBatchCpu<D: Domain>(\n\
         clk: in Clock<D>,\n\
         rst: in Reset<D>,\n\
         boot: in UInt<64>,\n\
         ticks: in UInt<64>,\n\
         irq: in UInt<12>,\n\
         mem_ready: in Bit,\n\
         mem_retry: in Bit,\n\
         mem_rdata: in UInt<64>,\n\
         mem_error: in Bit,\n\
         mem_valid: out Bit,\n\
         mem_store: out Bit,\n\
         mem_addr: out UInt<64>,\n\
         mem_size: out UInt<2>,\n\
         mem_wdata: out UInt<64>,\n\
         retire: out Bit,\n\
         pc: out UInt<64>,\n\
         insn: out UInt<32>,\n\
         rd: out UInt<5>,\n\
         data: out UInt<64>,\n\
         mode: out UInt<2>,\n\
         trap: out Bit\n\
         ) {\n",
    );
    s.push_str("    mem sram: [8] UInt<64>\n");
    s.push_str("    reg step: UInt<64> reset(rst, 0)\n");
    s.push_str("    reg acc: UInt<64> reset(rst, 0x1234)\n");
    s.push_str("    reg reg_pc: UInt<64> reset(rst, 0x80000000)\n");
    // Pure register-keyed heavy cone (exercises direct zero-pending memo under aot-prefix).
    s.push_str("    signal p0: UInt<64>\n    p0 := (acc xor 0x55aa) + 3\n");
    for i in 1..210 {
        s.push_str(&format!(
            "    signal p{i}: UInt<64>\n    p{i} := (p{} xor (p{} >> 3)) + {}\n",
            i - 1,
            i - 1,
            i * 7 + 1
        ));
    }
    // Driven-input-keyed heavy cone on `ticks` (exercises staged pending_k memo under aot-prefix).
    s.push_str("    signal t0: UInt<64>\n    t0 := (ticks + 19) xor 0xaa55\n");
    for i in 1..210 {
        s.push_str(&format!(
            "    signal t{i}: UInt<64>\n    t{i} := (t{} + (t{} >> 2)) xor {}\n",
            i - 1,
            i - 1,
            i * 11 + 5
        ));
    }
    // Request pattern based on step (never depends on mem_rdata / mem_error unless bad_feedback):
    // - step % 8 == 0: idle (valid = 0)
    // - step % 8 == 1: 8-byte store to DRAM_BASE + ((step * 8) & 0xff)
    // - step % 8 == 2: 8-byte load from DRAM_BASE + (((step - 1) * 8) & 0xff)
    // - step % 8 == 3: 4-byte store to DRAM_BASE + 512 + ((step * 4) & 0x7c)
    // - step % 8 == 4: 2-byte load from DRAM_BASE + 512 + (((step - 1) * 4) & 0x7c)
    // - step % 8 == 5: 1-byte store to DRAM_BASE + 1024 + (step & 0x3f)
    // - step % 8 == 6: if step == 14 => MMIO load (0x1000_0000); else if step == 22 => misaligned 4-byte load; else DRAM load
    // - step % 8 == 7: valid DRAM store + trap=1 on step == 23 (verifies SlowBefore does NOT write DRAM!)
    s.push_str("    signal phase: UInt<3>\n    phase := step[2:0]\n");
    s.push_str("    signal is_mmio: Bit\n    is_mmio := step == 14\n");
    s.push_str("    signal is_misalign: Bit\n    is_misalign := step == 22\n");
    s.push_str("    signal is_trap_store: Bit\n    is_trap_store := step == 23\n");
    s.push_str("    signal active: Bit\n    active := step != 0\n");
    s.push_str("    signal req_valid: Bit\n");
    if bad_feedback {
        s.push_str("    req_valid := (phase != 0) and mem_rdata[0]\n");
    } else {
        s.push_str("    req_valid := (phase != 0) and active\n");
    }
    s.push_str("    signal req_store: Bit\n");
    s.push_str("    req_store := (phase == 1) or (phase == 3) or (phase == 5) or (phase == 7)\n");
    s.push_str("    signal sub2: UInt<64>\n    sub2 := select priority { phase == 2 => 1, default => 0, }\n");
    s.push_str("    signal sub4: UInt<64>\n    sub4 := select priority { phase == 4 => 1, default => 0, }\n");
    s.push_str("    signal err64: UInt<64>\n    err64 := select priority { mem_error => 1, default => 0, }\n");
    s.push_str("    signal off8: UInt<64>\n    off8 := ((step - sub2) << 3) and 0xff\n");
    s.push_str("    signal off4: UInt<64>\n    off4 := 512 + (((step - sub4) << 2) and 0x7c)\n");
    s.push_str("    signal off1: UInt<64>\n    off1 := 1024 + (step and 0x3f)\n");
    s.push_str(
        "    signal req_addr: UInt<64>\n\
         req_addr := select priority {\n\
           is_mmio => 0x10000000,\n\
           is_misalign => boot + 3,\n\
           (phase == 1) or (phase == 2) => boot + off8,\n\
           (phase == 3) or (phase == 4) => boot + off4,\n\
           phase == 5 => boot + off1,\n\
           default => boot + 128,\n\
         }\n",
    );
    s.push_str(
        "    signal req_size: UInt<2>\n\
         req_size := select priority {\n\
           is_mmio => 0,\n\
           is_misalign => 2,\n\
           (phase == 1) or (phase == 2) => 3,\n\
           phase == 3 => 2,\n\
           phase == 4 => 1,\n\
           phase == 5 => 0,\n\
           default => 3,\n\
         }\n",
    );
    s.push_str("    signal req_wdata: UInt<64>\n    req_wdata := (acc xor (step << 16)) + 0x101\n");
    s.push_str("    mem_valid := req_valid\n");
    s.push_str("    mem_store := req_store\n");
    s.push_str("    mem_addr := req_addr\n");
    s.push_str("    mem_size := req_size\n");
    s.push_str("    mem_wdata := req_wdata\n");

    // Response-dependent observation & next-state logic
    s.push_str("    signal resp_mix: UInt<64>\n");
    s.push_str(
        "    resp_mix := (mem_rdata xor p209 xor t209 xor zext<64>(irq) xor err64) + sram[step[2:0]]\n",
    );
    s.push_str("    retire := active and (step[0] == 1) and (not is_trap_store)\n");
    s.push_str("    pc := reg_pc\n");
    s.push_str("    insn := resp_mix[31:0]\n");
    s.push_str("    rd := step[4:0]\n");
    s.push_str("    data := resp_mix\n");
    s.push_str("    mode := step[2:1]\n");
    s.push_str("    trap := active and is_trap_store\n");

    // Edge updates (registers + synchronous RAM write + optional assertion)
    s.push_str("    next step := step + 1\n");
    s.push_str("    next reg_pc := reg_pc + 4\n");
    s.push_str("    next acc := select priority { mem_ready and (not mem_retry) => acc xor resp_mix, default => acc, }\n");
    s.push_str("    mem_write(sram, clk, active and (step[1:0] == 0), step[2:0], resp_mix)\n");
    if let Some(fail_step) = with_assert_fail_at {
        s.push_str(&format!("    assert(step != {fail_step})\n"));
    }
    s.push_str("}\n");
    s
}

fn binding_for(s: &JitStepper) -> AotBatchBindingV1 {
    AotBatchBindingV1 {
        clk: s.port("clk").unwrap(),
        rst: s.port("rst").unwrap(),
        boot: s.port("boot").unwrap(),
        ticks: s.port("ticks").unwrap(),
        irq: s.port("irq").unwrap(),
        mem_ready: s.port("mem_ready").unwrap(),
        mem_retry: s.port("mem_retry").unwrap(),
        mem_rdata: s.port("mem_rdata").unwrap(),
        mem_error: s.port("mem_error").unwrap(),
        mem_valid: s.port("mem_valid").unwrap(),
        mem_store: s.port("mem_store").unwrap(),
        mem_addr: s.port("mem_addr").unwrap(),
        mem_size: s.port("mem_size").unwrap(),
        mem_wdata: s.port("mem_wdata").unwrap(),
        retire: s.port("retire").unwrap(),
        pc: s.port("pc").unwrap(),
        insn: s.port("insn").unwrap(),
        rd: s.port("rd").unwrap(),
        data: s.port("data").unwrap(),
        mode: s.port("mode").unwrap(),
        trap: s.port("trap").unwrap(),
        dram_base: DRAM_BASE,
        dram_len: DRAM_LEN as u64,
        reset_cycles: 4,
        ticks_div: 10,
        timer_irq_mask: 128,
    }
}

fn fold_event(h: u64, words: &[u64]) -> u64 {
    let mut x = h;
    for &w in words {
        x = x.rotate_left(7) ^ w;
    }
    x.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn dram_read(ram: &[u8], off: usize, n: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..n {
        v |= u64::from(ram[off + i]) << (8 * i);
    }
    v
}

fn dram_write(ram: &mut [u8], off: usize, n: usize, data: u64) {
    for i in 0..n {
        ram[off + i] = (data >> (8 * i)) as u8;
    }
}

struct ScalarState {
    ram: Vec<u8>,
    totals: AotBatchTotalsV1,
    events: Vec<(Vec<u64>, bool)>,
    cur_ticks: u64,
    cur_irq: u64,
    cur_rdata: u64,
    cur_err: bool,
    compare: u64,
}

impl ScalarState {
    fn new(compare: u64) -> Self {
        let mut ram = vec![0u8; DRAM_LEN];
        for (i, b) in ram.iter_mut().enumerate() {
            *b = ((i * 37 + 13) & 0xff) as u8;
        }
        Self {
            ram,
            totals: AotBatchTotalsV1::default(),
            events: Vec::new(),
            cur_ticks: 0,
            cur_irq: 0,
            cur_rdata: 0,
            cur_err: false,
            compare,
        }
    }

    fn init_stepper(&self, s: &mut JitStepper, b: &AotBatchBindingV1) {
        s.drive(b.boot, DRAM_BASE).unwrap();
        s.drive(b.mem_ready, 1).unwrap();
        s.drive(b.mem_retry, 0).unwrap();
        s.drive(b.mem_error, 0).unwrap();
        s.drive(b.mem_rdata, 0).unwrap();
    }

    fn step_one(&mut self, s: &mut JitStepper, b: &AotBatchBindingV1, cycle: u64) {
        let reset = cycle < 4;
        let ticks = cycle / 10;
        let irq = if ticks >= self.compare { 128 } else { 0 };
        let timer_changed = if cycle == 0 {
            s.drive(b.rst, 1).unwrap();
            s.drive(b.ticks, ticks).unwrap();
            s.drive(b.irq, irq).unwrap();
            self.cur_ticks = ticks;
            self.cur_irq = irq;
            true
        } else {
            if cycle == 4 {
                s.drive(b.rst, 0).unwrap();
            }
            let tc = ticks != self.cur_ticks;
            let ic = irq != self.cur_irq;
            if tc {
                s.drive(b.ticks, ticks).unwrap();
                self.cur_ticks = ticks;
            }
            if ic {
                s.drive(b.irq, irq).unwrap();
                self.cur_irq = irq;
            }
            tc || ic
        };
        s.settle();
        let valid = !reset && s.read(b.mem_valid).unwrap() != 0;
        let req = if valid {
            let store = s.read(b.mem_store).unwrap() != 0;
            let addr = s.read(b.mem_addr).unwrap();
            let size = s.read(b.mem_size).unwrap();
            let n = 1usize << size;
            let data = if store { s.read(b.mem_wdata).unwrap() } else { 0 };
            let off = addr.wrapping_sub(DRAM_BASE);
            let is_dram = off <= (DRAM_LEN - n) as u64;
            let (value, error) = if (addr & (n as u64 - 1)) != 0 {
                (0, true)
            } else if is_dram {
                if store {
                    (0, false)
                } else {
                    (dram_read(&self.ram, off as usize, n), false)
                }
            } else if addr == MMIO_ADDR && n == 1 && !store {
                (0x60, false)
            } else {
                (0, true)
            };
            if error != self.cur_err {
                s.drive(b.mem_error, error.into()).unwrap();
                self.cur_err = error;
            }
            if value != self.cur_rdata {
                s.drive(b.mem_rdata, value).unwrap();
                self.cur_rdata = value;
            }
            s.settle();
            if !error && store && is_dram {
                dram_write(&mut self.ram, off as usize, n, data);
                self.totals.writes += 1;
            }
            Some((addr, n as u64, store, data, value, error, is_dram))
        } else {
            None
        };

        if timer_changed {
            let pkt = [cycle, 4, ticks, irq];
            self.totals.checksum = fold_event(self.totals.checksum, &pkt);
            self.events.push((pkt.to_vec(), false));
        }
        if let Some((addr, n, store, data, value, error, is_dram)) = req {
            self.totals.bus += 1;
            let pkt = [cycle, 1, addr, n, store.into(), data, value, error.into()];
            self.totals.checksum = fold_event(self.totals.checksum, &pkt);
            self.events.push((pkt.to_vec(), !is_dram || error));
        }
        if !reset && s.read(b.retire).unwrap() != 0 {
            self.totals.retired += 1;
            let pc = s.read(b.pc).unwrap();
            let mode = s.read(b.mode).unwrap();
            let insn = s.read(b.insn).unwrap();
            let rd = s.read(b.rd).unwrap();
            let data = s.read(b.data).unwrap();
            let virgin = self.totals.first_retire[mode as usize].is_none();
            if virgin {
                self.totals.first_retire[mode as usize] = Some((cycle, pc, insn));
            }
            let save = virgin || self.totals.retired.is_multiple_of(1_000_000);
            let pkt = [cycle, 2, pc, mode, insn, rd, data];
            self.totals.checksum = fold_event(self.totals.checksum, &pkt);
            self.events.push((pkt.to_vec(), save));
        }
        if !reset && s.read(b.trap).unwrap() != 0 {
            self.totals.traps += 1;
            let pkt = [cycle, 3, s.read(b.pc).unwrap(), s.read(b.mode).unwrap()];
            self.totals.checksum = fold_event(self.totals.checksum, &pkt);
            self.events.push((pkt.to_vec(), true));
        }
        s.commit().unwrap();
    }
}

#[test]
fn batch_v1_matches_jit_and_scalar_aot_across_budgets_slowbefore_and_restart() {
    let source = mini_batch_cpu_source(None, false);
    let ir = workload::compile(&[("mini_batch", &source)]);
    let design = SimDesign::lower(&ir, "MiniBatchCpu", &Default::default()).unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let mut jit = JitStepper::new(&design).unwrap();
    let b = binding_for(&jit);
    // SAFETY: private test-owned temporary directory.
    let mut scalar_aot = unsafe { JitStepper::with_aot(&design, None, cache.path()) }.unwrap();
    assert!(!scalar_aot.has_aot_batch());
    // SAFETY: private test-owned temporary directory.
    let mut fused = unsafe { JitStepper::with_aot_batch(&design, cache.path(), b) }.unwrap();
    assert!(fused.has_aot_batch());

    let limit = 64u64;
    let compare = 3u64; // triggers timer IRQ at cycle 30

    let mut ref_jit = ScalarState::new(compare);
    ref_jit.init_stepper(&mut jit, &b);
    let mut ref_aot = ScalarState::new(compare);
    ref_aot.init_stepper(&mut scalar_aot, &b);
    let mut ram_before_27 = [0u8; 8];
    let mut ram_after_27 = [0u8; 8];
    for c in 0..limit {
        if c == 27 {
            ram_before_27.copy_from_slice(&ref_jit.ram[128..136]);
        }
        ref_jit.step_one(&mut jit, &b, c);
        ref_aot.step_one(&mut scalar_aot, &b, c);
        if c == 27 {
            ram_after_27.copy_from_slice(&ref_jit.ram[128..136]);
        }
    }
    assert_ne!(ram_before_27, ram_after_27, "cycle 27 must modify DRAM[128..136]");
    assert_eq!(ref_jit.totals, ref_aot.totals);
    assert_eq!(ref_jit.ram, ref_aot.ram);
    assert_eq!(ref_jit.events, ref_aot.events);
    jit.settle();
    let expected_pc = jit.read(b.pc).unwrap();
    let expected_data = jit.read(b.data).unwrap();

    for cap in [1u64, 2, 7, 64] {
        for with_observer in [false, true] {
            fused.restart();
            let mut st = ScalarState::new(compare);
            st.init_stepper(&mut fused, &b);
            let mut c = 0u64;
            let mut slow_count = 0u64;
            let mut fast_edges = 0u64;
            while c < limit {
                if c < 4 {
                    st.step_one(&mut fused, &b, c);
                    c += 1;
                    continue;
                }
                let budget = (limit - c).min(cap);
                let progress = if with_observer {
                    let events = &mut st.events;
                    let mut obs = |w: &[u64], save: bool| -> io::Result<()> {
                        events.push((w.to_vec(), save));
                        Ok(())
                    };
                    fused
                        .run_batch_v1(&mut st.ram, &mut st.totals, compare, budget, Some(&mut obs))
                        .unwrap()
                } else {
                    fused
                        .run_batch_v1(&mut st.ram, &mut st.totals, compare, budget, None)
                        .unwrap()
                };
                fast_edges += progress.done;
                c += progress.done;
                assert_eq!(fused.cycle(), c);
                st.cur_ticks = progress.last_ticks;
                st.cur_irq = progress.last_irq;
                st.cur_rdata = progress.last_rdata;
                st.cur_err = progress.last_error;
                match progress.exit {
                    AotBatchExitV1::Budget | AotBatchExitV1::Chunk => {
                        assert_eq!(progress.done, budget);
                    }
                    AotBatchExitV1::SlowBefore => {
                        assert!(progress.done < budget);
                        slow_count += 1;
                        // Verify trap+store cycle (step=23 -> cycle=27) did NOT touch DRAM before scalar runs!
                        if c == 27 {
                            assert_eq!(
                                &st.ram[128..136],
                                &ram_before_27,
                                "SlowBefore must not write DRAM prior to scalar commit"
                            );
                        }
                        st.step_one(&mut fused, &b, c);
                        if c == 27 {
                            assert_eq!(
                                &st.ram[128..136],
                                &ram_after_27,
                                "scalar commit after SlowBefore must write DRAM once"
                            );
                        }
                        c += 1;
                    }
                    other => panic!("unexpected exit {other:?}"),
                }
            }
            assert!(fast_edges > 0, "expected fast edges for cap={cap}");
            assert!(slow_count >= 3, "expected MMIO + misalign + trap SlowBefore exits");
            assert_eq!(st.totals, ref_jit.totals, "totals mismatch cap={cap} obs={with_observer}");
            assert_eq!(st.ram, ref_jit.ram, "ram mismatch cap={cap} obs={with_observer}");
            if with_observer {
                assert_eq!(st.events, ref_jit.events, "events mismatch cap={cap}");
            }
            fused.settle();
            assert_eq!(fused.read(b.pc).unwrap(), expected_pc);
            assert_eq!(fused.read(b.data).unwrap(), expected_data);
        }
    }
}

#[test]
fn batch_v1_handles_assertions_observer_error_and_rejects_bad_designs() {
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

    // 1) Reject design where mem_rdata feeds mem_valid
    let bad_src = mini_batch_cpu_source(None, true);
    let bad_ir = workload::compile(&[("bad_batch", &bad_src)]);
    let bad_design = SimDesign::lower(&bad_ir, "MiniBatchCpu", &Default::default()).unwrap();
    let probe = JitStepper::new(&bad_design).unwrap();
    let bad_binding = binding_for(&probe);
    // SAFETY: private test-owned temporary directory.
    assert!(unsafe { JitStepper::with_aot_batch(&bad_design, cache.path(), bad_binding) }.is_err());

    // 2) Edge assertion inside batch run
    let assert_src = mini_batch_cpu_source(Some(10), false);
    let assert_ir = workload::compile(&[("assert_batch", &assert_src)]);
    let assert_design = SimDesign::lower(&assert_ir, "MiniBatchCpu", &Default::default()).unwrap();
    let mut jit = JitStepper::new(&assert_design).unwrap();
    let b = binding_for(&jit);
    // SAFETY: private test-owned temporary directory.
    let mut fused = unsafe { JitStepper::with_aot_batch(&assert_design, cache.path(), b) }.unwrap();

    let mut st = ScalarState::new(u64::MAX);
    st.init_stepper(&mut fused, &b);
    for c in 0..4 {
        st.step_one(&mut fused, &b, c);
    }
    // Reject bad budgets / RAM lengths / non-Dirty state
    assert!(fused.run_batch_v1(&mut st.ram, &mut st.totals, u64::MAX, 0, None).is_err());
    assert!(fused.run_batch_v1(&mut vec![0u8; 64], &mut st.totals, u64::MAX, 4, None).is_err());
    fused.settle();
    assert!(fused.run_batch_v1(&mut st.ram, &mut st.totals, u64::MAX, 4, None).is_err());
    // Reset cleanly via restart and run until assertion failure at step=10 (cycle 14 -> edge 15)
    fused.restart();
    let mut st = ScalarState::new(u64::MAX);
    st.init_stepper(&mut fused, &b);
    for c in 0..4 {
        st.step_one(&mut fused, &b, c);
    }
    let progress = fused
        .run_batch_v1(&mut st.ram, &mut st.totals, u64::MAX, 32, None)
        .unwrap();
    match progress.exit {
        AotBatchExitV1::AssertionFailed { cycle, id } => {
            assert_eq!(fused.failure(), Some((cycle, id)));
            // Compare with JIT failure cycle & id
            let mut jst = ScalarState::new(u64::MAX);
            jst.init_stepper(&mut jit, &b);
            for c in 0..cycle {
                jst.step_one(&mut jit, &b, c);
            }
            assert_eq!(jit.failure(), Some((cycle, id)));
        }
        other => panic!("expected AssertionFailed, got {other:?}"),
    }

    // 3) Observer error poisons stepper until restart()
    fused.restart();
    let mut st = ScalarState::new(u64::MAX);
    st.init_stepper(&mut fused, &b);
    for c in 0..4 {
        st.step_one(&mut fused, &b, c);
    }
    let mut failing_obs = |_w: &[u64], _save: bool| -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "disk full"))
    };
    let err = fused
        .run_batch_v1(&mut st.ram, &mut st.totals, u64::MAX, 8, Some(&mut failing_obs))
        .unwrap_err();
    assert!(err.to_string().contains("disk full"));
    assert!(fused.run_batch_v1(&mut st.ram, &mut st.totals, u64::MAX, 1, None).is_err());
    assert!(fused.drive(b.rst, 0).is_err());
    // Restart clears poison
    fused.restart();
    assert!(fused.drive(b.boot, DRAM_BASE).is_ok());
}

#[test]
fn request_value_shared_with_response_memo_must_be_fresh() {
    for depth in [40, 116] {
        let source = mini_batch_cpu_source(None, false);
        let mut source = source.split("    mem sram:").next().unwrap().to_owned();
        source.push_str("    reg step: UInt<64> reset(rst, 0)\n    next step := step + 1\n");
        source.push_str("    signal x: UInt<64>\n    x := (step xor 0x55) + 3\n");
        source.push_str("    signal t0: UInt<64>\n    t0 := x xor mem_rdata\n");
        for i in 1..depth {
            source.push_str(&format!(
                "    signal t{i}: UInt<64>\n    t{i} := (t{} + (t{} >> 2)) xor {}\n",
                i - 1,
                i - 1,
                i * 11 + 5
            ));
        }
        source.push_str(
            "    mem_valid := 1\n    mem_store := 1\n    mem_addr := boot\n    mem_size := 3\n    mem_wdata := x\n",
        );
        source.push_str(&format!(
            "    retire := 1\n    pc := step\n    insn := 3\n    rd := 0\n    data := t{}\n    mode := 0\n    trap := 0\n}}\n",
            depth - 1
        ));
        let ir = workload::compile(&[("mini_batch", &source)]);
        let design = SimDesign::lower(&ir, "MiniBatchCpu", &Default::default()).unwrap();
        let cache = tempfile::tempdir().unwrap();
        fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

        let mut jit = JitStepper::new(&design).unwrap();
        let b = binding_for(&jit);
        // SAFETY: trusted compiler and private directory owned by the test.
        let mut scalar_aot = unsafe { JitStepper::with_aot(&design, None, cache.path()) }.unwrap();
        // SAFETY: trusted compiler and private directory owned by the test.
        let mut fused = unsafe { JitStepper::with_aot_batch(&design, cache.path(), b) }.unwrap();
        assert!(fused.has_aot_batch());

        let mut ref_jit = ScalarState::new(3);
        ref_jit.init_stepper(&mut jit, &b);
        let mut ref_aot = ScalarState::new(3);
        ref_aot.init_stepper(&mut scalar_aot, &b);
        for c in 0..6 {
            ref_jit.step_one(&mut jit, &b, c);
            ref_aot.step_one(&mut scalar_aot, &b, c);
        }
        assert_eq!(dram_read(&ref_jit.ram, 0, 8), 87);
        assert_eq!(dram_read(&ref_aot.ram, 0, 8), 87);
        assert_eq!(ref_jit.totals, ref_aot.totals);

        for trace in [false, true] {
            for cap in [1u64, 2] {
                fused.restart();
                let mut st = ScalarState::new(3);
                st.init_stepper(&mut fused, &b);
                for c in 0..4 {
                    st.step_one(&mut fused, &b, c);
                }
                let mut total_done = 0u64;
                let mut sink = |w: &[u64], save: bool| -> io::Result<()> {
                    st.events.push((w.to_vec(), save));
                    Ok(())
                };
                for _ in 0..(2 / cap) {
                    let progress = fused
                        .run_batch_v1(
                            &mut st.ram,
                            &mut st.totals,
                            3,
                            cap,
                            if trace { Some(&mut sink) } else { None },
                        )
                        .unwrap();
                    assert_eq!(progress.done, cap);
                    total_done += progress.done;
                }
                assert!(total_done >= 1);
                assert_eq!(
                    dram_read(&st.ram, 0, 8),
                    87,
                    "depth={depth}, cap={cap}, trace={trace}"
                );
                assert_eq!(st.ram, ref_jit.ram, "depth={depth}, cap={cap}, trace={trace}");
                assert_eq!(
                    st.totals, ref_jit.totals,
                    "depth={depth}, cap={cap}, trace={trace}"
                );
                if trace {
                    assert_eq!(
                        st.events, ref_jit.events,
                        "depth={depth}, cap={cap}, trace={trace}"
                    );
                }
            }
        }
    }
}

#[test]
fn non_request_early_consumer_of_response_memo_intermediate_must_be_fresh() {
    for depth in [40, 116] {
        let source = mini_batch_cpu_source(None, false);
        let mut source = source.split("    mem sram:").next().unwrap().to_owned();
        source.push_str("    reg step: UInt<64> reset(rst, 0)\n");
        source.push_str("    reg side_reg: UInt<64> reset(rst, 17)\n");
        source.push_str("    next step := step + 1\n");
        // Shared intermediate `x` is consumed by BOTH:
        // 1) a response-keyed heavy cone (`t0..t{depth-1}` with keys `{step, mem_rdata}`)
        // 2) a non-request root arithmetic/mux tree (`mid`) that feeds BOTH an edge
        //    register (`side_reg`) and `mem_wdata` (not a direct Copy to mem_wdata).
        source.push_str("    signal x: UInt<64>\n    x := (step xor 0x55) + 3\n");
        source.push_str(
            "    signal mid: UInt<64>\n\
             mid := select priority {\n\
               step[0] == 1 => ((x + 17) xor 0x33) + side_reg,\n\
               default => ((x * 3) + 5) xor side_reg,\n\
             }\n",
        );
        source.push_str("    next side_reg := (mid xor (step << 2)) + 1\n");
        source.push_str("    signal t0: UInt<64>\n    t0 := x xor mem_rdata\n");
        for i in 1..depth {
            source.push_str(&format!(
                "    signal t{i}: UInt<64>\n    t{i} := (t{} + (t{} >> 2)) xor {}\n",
                i - 1,
                i - 1,
                i * 11 + 5
            ));
        }
        source.push_str(
            "    mem_valid := 1\n    mem_store := 1\n    mem_addr := boot + ((step and 7) << 3)\n    mem_size := 3\n    mem_wdata := mid + 1\n",
        );
        source.push_str(&format!(
            "    retire := 1\n    pc := side_reg\n    insn := mid[31:0]\n    rd := 0\n    data := t{} xor mid\n    mode := 0\n    trap := 0\n}}\n",
            depth - 1
        ));

        let ir = workload::compile(&[("mini_batch", &source)]);
        let design = SimDesign::lower(&ir, "MiniBatchCpu", &Default::default()).unwrap();
        let cache = tempfile::tempdir().unwrap();
        fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

        let mut jit = JitStepper::new(&design).unwrap();
        let b = binding_for(&jit);
        // SAFETY: trusted compiler and private directory owned by the test.
        let mut scalar_aot = unsafe { JitStepper::with_aot(&design, None, cache.path()) }.unwrap();
        // SAFETY: trusted compiler and private directory owned by the test.
        let mut fused = unsafe { JitStepper::with_aot_batch(&design, cache.path(), b) }.unwrap();
        assert!(fused.has_aot_batch());

        let limit = 12u64;
        let mut ref_jit = ScalarState::new(3);
        ref_jit.init_stepper(&mut jit, &b);
        let mut ref_aot = ScalarState::new(3);
        ref_aot.init_stepper(&mut scalar_aot, &b);
        for c in 0..limit {
            ref_jit.step_one(&mut jit, &b, c);
            ref_aot.step_one(&mut scalar_aot, &b, c);
        }
        assert_eq!(ref_jit.ram, ref_aot.ram);
        assert_eq!(ref_jit.totals, ref_aot.totals);
        jit.settle();
        let expected_pc = jit.read(b.pc).unwrap();
        let expected_data = jit.read(b.data).unwrap();

        for trace in [false, true] {
            for cap in [1u64, 2, 8] {
                fused.restart();
                let mut st = ScalarState::new(3);
                st.init_stepper(&mut fused, &b);
                for c in 0..4 {
                    st.step_one(&mut fused, &b, c);
                }
                let mut c = 4u64;
                while c < limit {
                    let budget = (limit - c).min(cap);
                    let progress = if trace {
                        let events = &mut st.events;
                        let mut sink = |w: &[u64], save: bool| -> io::Result<()> {
                            events.push((w.to_vec(), save));
                            Ok(())
                        };
                        fused
                            .run_batch_v1(&mut st.ram, &mut st.totals, 3, budget, Some(&mut sink))
                            .unwrap()
                    } else {
                        fused
                            .run_batch_v1(&mut st.ram, &mut st.totals, 3, budget, None)
                            .unwrap()
                    };
                    assert_eq!(progress.done, budget);
                    c += progress.done;
                }
                assert_eq!(st.ram, ref_jit.ram, "depth={depth}, cap={cap}, trace={trace}");
                assert_eq!(
                    st.totals, ref_jit.totals,
                    "depth={depth}, cap={cap}, trace={trace}"
                );
                if trace {
                    assert_eq!(
                        st.events, ref_jit.events,
                        "depth={depth}, cap={cap}, trace={trace}"
                    );
                }
                fused.settle();
                assert_eq!(fused.read(b.pc).unwrap(), expected_pc);
                assert_eq!(fused.read(b.data).unwrap(), expected_data);
            }
        }
    }
}
