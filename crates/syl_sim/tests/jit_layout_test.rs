#[allow(dead_code)]
#[path = "../examples/bench_cpu_2d/workload.rs"]
mod workload;

use syl_sim::{HwDirection, JitStepOptions, JitStepper, SimDesign};

#[test]
fn resident_state_and_shared_expressions_match_full_steps_across_feedback_and_restart() {
    for case in [
        "Fault",
        "LaneArray-N4",
        "SimpleDualPortRam",
        "SharedRamArbiter",
    ] {
        let (ir, top, params) = workload::fixture(case);
        let design = SimDesign::lower(&ir, top, &params).unwrap();
        let inputs = workload::ports(&design, HwDirection::In);
        let outputs = workload::ports(&design, HwDirection::Out);
        let request = outputs[0].id;
        let mut baseline = JitStepper::new(&design).unwrap();
        for (dedup, writeback) in [(true, false), (false, true), (true, true)] {
            let options = JitStepOptions {
                dedup,
                writeback,
                ..Default::default()
            };
            let mut candidate =
                JitStepper::with_options(&design, Some(&[request]), options).unwrap();
            for run in 0..2 {
                baseline.restart();
                candidate.restart();
                for cycle in 1..=48 {
                    for response in [false, true] {
                        for &input in &inputs {
                            for limb in 0..input.width.div_ceil(64) {
                                let sample = if (9..=16).contains(&cycle) { 9 } else { cycle };
                                let value = if input.inject {
                                    u64::from(cycle == 24)
                                } else {
                                    workload::stimulus(
                                        input,
                                        limb,
                                        run * 2 + usize::from(response),
                                        sample,
                                    )
                                };
                                baseline.drive_word(input.id, limb as usize, value).unwrap();
                                candidate
                                    .drive_word(input.id, limb as usize, value)
                                    .unwrap();
                            }
                        }
                        baseline.settle();
                        if response {
                            candidate.settle();
                        } else {
                            candidate.settle_requests();
                        }
                        for output in &outputs {
                            if response || output.id == request {
                                for limb in 0..output.width.div_ceil(64) as usize {
                                    assert_eq!(
                                        baseline.read_word(output.id, limb).unwrap(),
                                        candidate.read_word(output.id, limb).unwrap(),
                                        "{case} {options:?} cycle {cycle}, response {response}, limb {limb}"
                                    );
                                }
                            }
                        }
                    }
                    baseline.commit().unwrap();
                    candidate.commit().unwrap();
                    assert_eq!(baseline.failure(), candidate.failure());
                    assert_eq!(candidate.cycle(), cycle);
                    if case == "Fault" && cycle >= 24 {
                        assert_eq!(candidate.failure().unwrap().0, 24);
                    }
                }
            }
        }
    }
}
