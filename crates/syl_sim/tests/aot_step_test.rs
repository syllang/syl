#![cfg(all(feature = "aot", target_os = "linux", target_pointer_width = "64"))]
#[allow(dead_code)]
#[path = "../examples/bench_cpu_2d/workload.rs"]
mod workload;
use std::{fs, os::unix::fs::PermissionsExt};
use syl_sim::{HwDirection, JitStepper, SimDesign};

#[test]
fn aot_matches_jit_across_feedback_restart_and_failure() {
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
    for case in [
        "Fault",
        "WideAluArray",
        "SimpleDualPortRam",
        "SharedRamArbiter",
    ] {
        let (ir, top, params) = workload::fixture(case);
        let design = SimDesign::lower(&ir, top, &params).unwrap();
        let inputs = workload::ports(&design, HwDirection::In);
        let outputs = workload::ports(&design, HwDirection::Out);
        let request = [outputs[0].id];
        let mut reference = JitStepper::new(&design).unwrap();
        for selected in [None, Some(request.as_slice())] {
            // SAFETY: test-owned private temporary directory, trusted local compiler.
            let mut candidate =
                unsafe { JitStepper::with_aot(&design, selected, cache.path()) }.unwrap();
            assert_eq!(candidate.backend(), "cpu-aot");
            assert!(candidate.code_bytes() > 0);
            for run in 0..2 {
                reference.restart();
                candidate.restart();
                assert_eq!(candidate.failure(), None);
                assert_eq!(candidate.cycle(), 0);
                for cycle in 1..=32 {
                    for feedback in [false, true] {
                        for &input in &inputs {
                            for limb in 0..input.width.div_ceil(64) {
                                let value = if input.inject {
                                    u64::from(cycle == 13)
                                } else {
                                    workload::stimulus(
                                        input,
                                        limb,
                                        run * 2 + usize::from(feedback),
                                        cycle,
                                    )
                                };
                                reference
                                    .drive_word(input.id, limb as usize, value)
                                    .unwrap();
                                candidate
                                    .drive_word(input.id, limb as usize, value)
                                    .unwrap();
                            }
                        }
                        reference.settle();
                        if feedback {
                            candidate.settle();
                            candidate.settle();
                        } else {
                            candidate.settle_requests();
                            if selected.is_some() {
                                assert!(candidate.commit().is_err());
                            }
                        }
                        for port in &outputs {
                            if !feedback && selected.is_some() && port.id != request[0] {
                                assert!(candidate.read(port.id).is_err());
                                continue;
                            }
                            for i in 0..port.width.div_ceil(64) as usize {
                                assert_eq!(
                                    candidate.read_word(port.id, i).unwrap(),
                                    reference.read_word(port.id, i).unwrap(),
                                    "{case} {cycle} word {i}"
                                );
                            }
                        }
                    }
                    reference.commit().unwrap();
                    candidate.commit().unwrap();
                    assert_eq!(candidate.failure(), reference.failure());
                    assert_eq!(candidate.cycle(), reference.cycle());
                    assert!(candidate.read(request[0]).is_err());
                }
                if case == "Fault" {
                    assert_eq!(candidate.failure().unwrap().0, 13);
                }
            }
        }
    }
    for entry in fs::read_dir(cache.path()).unwrap() {
        let source = fs::read_to_string(entry.unwrap().path().join("model.c")).unwrap();
        if cfg!(feature = "aot-cone") {
            assert_eq!(
                source.matches("/* aot-cone depth=3 min-work=64 */").count(),
                1
            );
            for name in ["syl_requests", "syl_full", "syl_ico", "syl_edge"] {
                let phase = format!("U {name}(U * __restrict p)");
                let marker = format!("/* aot-cone phase={name} guards=");
                assert_eq!(
                    source.matches(&phase).count(),
                    source.matches(&marker).count()
                );
            }
            assert!(source.contains("/* aot-cone phase=syl_edge guards=0 */"));
        } else {
            assert!(!source.contains("/* aot-cone"));
        }
    }
}

#[test]
fn aot_ico_feedback_slice_and_unchanged_input_skip_match_jit() {
    // Design with a large input-independent register cone and a small input-dependent feedback cone,
    // guaranteeing syl_ico is emitted and exercised across back-to-back feedback updates.
    let mut source = String::from(
        "cell IcoTest<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, fb: in UInt<32>, out_heavy: out UInt<32>, out_fb: out UInt<32>) {\n",
    );
    source.push_str("    reg acc: UInt<32> reset(rst, 1)\n");
    source.push_str("    signal s0: UInt<32>\n");
    source.push_str("    s0 := acc + 3\n");
    for i in 1..40 {
        source.push_str(&format!(
            "    signal s{i}: UInt<32>\n    s{i} := (s{} xor (s{} >> 3)) + {}\n",
            i - 1,
            i - 1,
            i * 7 + 1
        ));
    }
    source.push_str("    signal fb_val: UInt<32>\n");
    source.push_str("    fb_val := (s39 xor fb) + 1\n");
    source.push_str("    out_heavy := s39\n");
    source.push_str("    out_fb := fb_val\n");
    source.push_str("    next acc := fb_val\n");
    source.push_str("}\n");

    let ir = workload::compile(&[("ico", &source)]);
    let design = SimDesign::lower(&ir, "IcoTest", &Default::default()).unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let mut reference = JitStepper::new(&design).unwrap();
    // SAFETY: test-owned private temporary directory, trusted local compiler.
    let mut candidate = unsafe { JitStepper::with_aot(&design, None, cache.path()) }.unwrap();

    let entries: Vec<_> = fs::read_dir(cache.path())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(entries.len(), 1);
    let model_c = fs::read_to_string(entries[0].path().join("model.c")).unwrap();
    assert!(
        model_c.contains("U syl_ico(U * __restrict p)"),
        "expected syl_ico to be emitted in model.c"
    );

    let rst = candidate.port("rst").unwrap();
    let fb = candidate.port("fb").unwrap();
    let out_heavy = candidate.port("out_heavy").unwrap();
    let out_fb = candidate.port("out_fb").unwrap();

    for cycle in 0..24u64 {
        let rst_val = u64::from(cycle < 2);
        reference.drive(rst, rst_val).unwrap();
        candidate.drive(rst, rst_val).unwrap();
        reference.settle();
        candidate.settle();
        assert_eq!(
            candidate.read(out_heavy).unwrap(),
            reference.read(out_heavy).unwrap()
        );
        assert_eq!(
            candidate.read(out_fb).unwrap(),
            reference.read(out_fb).unwrap()
        );

        // Exercise unchanged-input skip (same value), changed feedback (syl_ico),
        // read/commit rejection after every drive, and back-to-back syl_ico.
        for step in [0u64, 0, cycle * 17 + 5, cycle * 17 + 5, cycle * 31 + 9] {
            let fb_val = step & 0xffff_ffff;
            candidate.drive(fb, fb_val).unwrap();
            reference.drive(fb, fb_val).unwrap();
            assert!(reference.read(out_fb).is_err());
            assert!(reference.commit().is_err());
            assert!(candidate.read(out_fb).is_err());
            assert!(candidate.commit().is_err());
            reference.settle();
            let expected_fb = reference.read(out_fb).unwrap();
            candidate.settle();
            assert_eq!(
                candidate.read(out_heavy).unwrap(),
                reference.read(out_heavy).unwrap()
            );
            assert_eq!(candidate.read(out_fb).unwrap(), expected_fb);
        }

        reference.commit().unwrap();
        candidate.commit().unwrap();
    }
}

#[test]
fn aot_same_value_drive_preserves_jit_state_machine_contract() {
    let mut source = String::from(
        "cell StateParity<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, i: in Bit, fb: in UInt<32>, y: out Bit, out_heavy: out UInt<32>, out_fb: out UInt<32>) {\n",
    );
    source.push_str("    reg q: Bit reset(rst, 0)\n");
    source.push_str("    reg acc: UInt<32> reset(rst, 1)\n");
    source.push_str("    signal s0: UInt<32>\n");
    source.push_str("    s0 := acc + 3\n");
    for idx in 1..40 {
        source.push_str(&format!(
            "    signal s{idx}: UInt<32>\n    s{idx} := (s{} xor (s{} >> 3)) + {}\n",
            idx - 1,
            idx - 1,
            idx * 7 + 1
        ));
    }
    source.push_str("    signal fb_val: UInt<32>\n");
    source.push_str("    fb_val := (s39 xor fb) + 1\n");
    source.push_str("    next q := i\n");
    source.push_str("    next acc := fb_val\n");
    source.push_str("    y := q\n");
    source.push_str("    out_heavy := s39\n");
    source.push_str("    out_fb := fb_val\n");
    source.push_str("}\n");

    let ir = workload::compile(&[("state_parity", &source)]);
    let design = SimDesign::lower(&ir, "StateParity", &Default::default()).unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let probe = JitStepper::new(&design).unwrap();
    let i = probe.port("i").unwrap();
    let fb = probe.port("fb").unwrap();
    let y = probe.port("y").unwrap();
    let out_heavy = probe.port("out_heavy").unwrap();
    let out_fb = probe.port("out_fb").unwrap();

    // Case 1: settle() -> drive(same_val) (including drive(2) masked to 0 on 1-bit input)
    // must reject read() and commit() with cycle() == 0 until settle() is called again.
    {
        let mut jit = JitStepper::new(&design).unwrap();
        // SAFETY: test-owned private temporary directory, trusted local compiler.
        let mut aot = unsafe { JitStepper::with_aot(&design, None, cache.path()) }.unwrap();
        for val in [0u64, 2] {
            jit.restart();
            aot.restart();
            jit.settle();
            aot.settle();
            jit.drive(i, val).unwrap();
            aot.drive(i, val).unwrap();
            assert!(jit.read(y).is_err());
            assert!(aot.read(y).is_err());
            assert!(jit.commit().is_err());
            assert!(aot.commit().is_err());
            assert_eq!(jit.cycle(), 0);
            assert_eq!(aot.cycle(), 0);

            jit.settle();
            aot.settle();
            assert_eq!(aot.read(y).unwrap(), jit.read(y).unwrap());
            assert_eq!(aot.read(out_heavy).unwrap(), jit.read(out_heavy).unwrap());
            assert_eq!(aot.read(out_fb).unwrap(), jit.read(out_fb).unwrap());
            jit.commit().unwrap();
            aot.commit().unwrap();
            assert_eq!(jit.cycle(), 1);
            assert_eq!(aot.cycle(), 1);
        }
    }

    // Case 2: with_requests -> settle_requests() -> drive(same_val) must reject
    // read(req_port) and commit(); then settle_requests() allows read(req_port) only
    // and still rejects read(non_req_port) and commit(); then settle() allows all reads
    // and commit(), matching JIT across both Requests and RequestsSame transitions.
    {
        let req_ports = [y];
        let mut jit = JitStepper::with_requests(&design, &req_ports).unwrap();
        // SAFETY: test-owned private temporary directory, trusted local compiler.
        let mut aot =
            unsafe { JitStepper::with_aot(&design, Some(&req_ports), cache.path()) }.unwrap();
        for pre_full_settle in [false, true] {
            for val in [0u64, 2] {
                jit.restart();
                aot.restart();
                if pre_full_settle {
                    jit.settle();
                    aot.settle();
                }
                jit.settle_requests();
                aot.settle_requests();
                jit.drive(i, val).unwrap();
                aot.drive(i, val).unwrap();
                assert!(jit.read(y).is_err());
                assert!(aot.read(y).is_err());
                assert!(jit.commit().is_err());
                assert!(aot.commit().is_err());
                assert_eq!(jit.cycle(), 0);
                assert_eq!(aot.cycle(), 0);

                jit.settle_requests();
                aot.settle_requests();
                assert_eq!(aot.read(y).unwrap(), jit.read(y).unwrap());
                assert!(jit.read(out_fb).is_err());
                assert!(aot.read(out_fb).is_err());
                assert!(jit.commit().is_err());
                assert!(aot.commit().is_err());
                assert_eq!(jit.cycle(), 0);
                assert_eq!(aot.cycle(), 0);

                jit.settle();
                aot.settle();
                assert_eq!(aot.read(y).unwrap(), jit.read(y).unwrap());
                assert_eq!(aot.read(out_heavy).unwrap(), jit.read(out_heavy).unwrap());
                assert_eq!(aot.read(out_fb).unwrap(), jit.read(out_fb).unwrap());
                jit.commit().unwrap();
                aot.commit().unwrap();
                assert_eq!(jit.cycle(), 1);
                assert_eq!(aot.cycle(), 1);
            }
        }
    }

    // Case 3: settle() -> drive(same_val) -> drive(different_ico_val) must reject
    // read()/commit() before settle(), then settle() via syl_ico and match JIT.
    {
        let ico_cache = tempfile::tempdir().unwrap();
        fs::set_permissions(ico_cache.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut jit = JitStepper::new(&design).unwrap();
        // SAFETY: test-owned private temporary directory, trusted local compiler.
        let mut aot = unsafe { JitStepper::with_aot(&design, None, ico_cache.path()) }.unwrap();

        let entries: Vec<_> = fs::read_dir(ico_cache.path())
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(entries.len(), 1);
        let model_c = fs::read_to_string(entries[0].path().join("model.c")).unwrap();
        assert!(
            model_c.contains("U syl_ico(U * __restrict p)"),
            "expected syl_ico to be emitted for StateParity"
        );

        jit.settle();
        aot.settle();
        jit.drive(i, 2).unwrap();
        aot.drive(i, 2).unwrap();
        assert!(jit.read(out_fb).is_err());
        assert!(aot.read(out_fb).is_err());
        assert!(jit.commit().is_err());
        assert!(aot.commit().is_err());

        jit.drive(fb, 0x1234_5678).unwrap();
        aot.drive(fb, 0x1234_5678).unwrap();
        assert!(jit.read(out_fb).is_err());
        assert!(aot.read(out_fb).is_err());
        assert!(jit.commit().is_err());
        assert!(aot.commit().is_err());
        assert_eq!(aot.cycle(), 0);

        jit.settle();
        aot.settle();
        assert_eq!(aot.read(y).unwrap(), jit.read(y).unwrap());
        assert_eq!(aot.read(out_heavy).unwrap(), jit.read(out_heavy).unwrap());
        assert_eq!(aot.read(out_fb).unwrap(), jit.read(out_fb).unwrap());
        jit.commit().unwrap();
        aot.commit().unwrap();
        assert_eq!(aot.cycle(), jit.cycle());
    }
}

#[test]
fn aot_edge_reset_self_hold_and_multi_memo_match_jit() {
    // End-to-end Syl design exercising:
    // - >=10 reset registers with shared enables, 2-enable priority trees, and narrow widths
    // - assertion firing across both rst=0 and rst=1
    // - synchronous RAM write (Scatter)
    // - 2 disjoint heavy combinational cones (1-key and 2-key) for multi-region memoization
    let mut source = String::from(
        "cell EdgeAndMemo<D: Domain>(\n\
         clk: in Clock<D>, rst: in Reset<D>,\n\
         en_a: in Bit, en_b: in Bit, en_c: in Bit,\n\
         din: in UInt<32>, ok: in Bit,\n\
         out_sum: out UInt<32>, out_cone: out UInt<32>\n\
         ) {\n",
    );
    source.push_str("    mem ram: [8] UInt<32>\n");
    for r in 0..10 {
        source.push_str(&format!("    reg r{r}: UInt<32> reset(rst, {})\n", r * 3));
    }
    source.push_str("    reg narrow: UInt<8> reset(rst, 5)\n");
    // Shared enable en_a for r0..r3
    for r in 0..4 {
        source.push_str(&format!(
            "    next r{r} := select priority {{ en_a => din + {}, default => r{r}, }}\n",
            r + 1
        ));
    }
    // Active-low / inverted enable for r4, and en_b for r5
    source.push_str("    next r4 := select priority { not en_a => r4, default => din xor 17, }\n");
    source.push_str("    next r5 := select priority { en_b => r4 + 1, default => r5, }\n");
    // 2-enable priority tree for r6, r7
    source.push_str(
        "    next r6 := select priority { en_b => din, en_c => r6 + 7, default => r6, }\n",
    );
    source.push_str(
        "    next r7 := select priority { en_b => din xor 255, en_c => r7 + 9, default => r7, }\n",
    );
    // Unguarded registers r8, r9 (r8 depends on r0, r9 unconditionally increments)
    source.push_str("    next r8 := r0 + r9\n");
    source.push_str("    next r9 := r9 + 1\n");
    // Narrow 8-bit register gated on en_c
    source.push_str("    next narrow := select priority { en_c => din[7:0], default => narrow, }\n");
    // Synchronous RAM write gated on en_c
    source.push_str("    mem_write(ram, clk, en_c, r9[2:0], din + 42)\n");
    // Assertion that can fail when ok == 0
    source.push_str("    assert(ok)\n");

    // Heavy Cone 1 (1 key: r0)
    source.push_str("    signal c0: UInt<32>\n    c0 := r0 + 11\n");
    for i in 1..80 {
        source.push_str(&format!(
            "    signal c{i}: UInt<32>\n    c{i} := (c{} xor (c{} >> 2)) + {}\n",
            i - 1,
            i - 1,
            i * 5 + 3
        ));
    }
    // Heavy Cone 2 (2 keys: r6, r7)
    source.push_str("    signal d0: UInt<32>\n    d0 := (r6 xor r7) + 19\n");
    for i in 1..80 {
        source.push_str(&format!(
            "    signal d{i}: UInt<32>\n    d{i} := (d{} + (d{} >> 3)) xor {}\n",
            i - 1,
            i - 1,
            i * 11 + 7
        ));
    }
    source.push_str(
        "    out_sum := r0 + r1 + r2 + r3 + r4 + r5 + r6 + r7 + r8 + r9 + zext<32>(narrow) + ram[r9[2:0]]\n",
    );
    source.push_str("    out_cone := c79 xor d79\n");
    source.push_str("}\n");

    let ir = workload::compile(&[("edge_and_memo", &source)]);
    let design = SimDesign::lower(&ir, "EdgeAndMemo", &Default::default()).unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::set_permissions(cache.path(), fs::Permissions::from_mode(0o700)).unwrap();

    let mut jit = JitStepper::new(&design).unwrap();
    // SAFETY: test-owned private temporary directory, trusted local compiler.
    let mut aot = unsafe { JitStepper::with_aot(&design, None, cache.path()) }.unwrap();

    let entries: Vec<_> = fs::read_dir(cache.path())
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(entries.len(), 1);
    let model_c = fs::read_to_string(entries[0].path().join("model.c")).unwrap();
    assert!(
        model_c.contains("syl_edge_cold"),
        "expected reset fast-path in model.c"
    );
    assert!(
        model_c.contains("/* aot-edge rst="),
        "expected aot-edge marker in model.c"
    );
    if cfg!(feature = "aot-prefix") {
        assert!(
            model_c.contains("regions=2 "),
            "expected 2 disjoint memo regions in model.c"
        );
    }

    let rst = jit.port("rst").unwrap();
    let en_a = jit.port("en_a").unwrap();
    let en_b = jit.port("en_b").unwrap();
    let en_c = jit.port("en_c").unwrap();
    let din = jit.port("din").unwrap();
    let ok = jit.port("ok").unwrap();
    let out_sum = jit.port("out_sum").unwrap();
    let out_cone = jit.port("out_cone").unwrap();

    for run in 0..2u64 {
        jit.restart();
        aot.restart();
        let mut rng = 0x1234_5678_9abc_def0u64 ^ (run.wrapping_mul(0x9e37_79b9));
        for cycle in 0..64u64 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let rst_v = u64::from(cycle < 2 || cycle == 30 || cycle == 31);
            let ea = u64::from(rng & 3 == 0);
            let eb = u64::from((rng >> 2) & 3 == 0);
            let ec = u64::from((rng >> 4) & 3 == 0);
            let d = (rng >> 8) & 0xffff_ffff;
            // Trigger assertion failure on cycle 50 (rst=0) in run 0 and cycle 30 (rst=1) in run 1.
            let ok_v = u64::from(!((run == 0 && cycle == 50) || (run == 1 && cycle == 30)));
            for sim in [&mut jit, &mut aot] {
                sim.drive(rst, rst_v).unwrap();
                sim.drive(en_a, ea).unwrap();
                sim.drive(en_b, eb).unwrap();
                sim.drive(en_c, ec).unwrap();
                sim.drive(din, d).unwrap();
                sim.drive(ok, ok_v).unwrap();
                sim.settle();
            }
            assert_eq!(
                aot.read(out_sum).unwrap(),
                jit.read(out_sum).unwrap(),
                "run={run} cycle={cycle} out_sum"
            );
            assert_eq!(
                aot.read(out_cone).unwrap(),
                jit.read(out_cone).unwrap(),
                "run={run} cycle={cycle} out_cone"
            );
            jit.commit().unwrap();
            aot.commit().unwrap();
            assert_eq!(aot.failure(), jit.failure(), "run={run} cycle={cycle} failure");
            assert_eq!(aot.cycle(), jit.cycle());
        }
    }
}
