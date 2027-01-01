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
