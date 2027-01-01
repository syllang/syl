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
            for name in ["syl_requests", "syl_full", "syl_edge"] {
                let phase = format!("U {name}(U *p)");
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
