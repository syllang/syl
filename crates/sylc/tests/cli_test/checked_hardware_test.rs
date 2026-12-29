use super::{TestProject, failure, report, success};

#[test]
fn checked_fsm_is_validated_in_its_defining_file_and_reports_both_state_locations() {
    let p = TestProject::new();
    let device = include_str!("../../../../examples/mvp/job_controller.syl");
    p.write("controller.syl", device);
    p.write(
        "client.syl",
        "use controller.JobController
        use controller.Phase
        cell Top<D:Domain>(clk:in Clock<D>,rst:in Reset<D>,go:in Bit)->result:Phase {
            let job = place JobController<D>(clk:clk,rst:rst,start:go,finish:go,accept:go,cancel:0)
            result := job
        }",
    );
    let check = || {
        p.run(
            "",
            &[
                "check",
                "--no-std",
                "client.syl",
                "controller.syl",
                "--diagnostics-format",
                "json",
            ],
        )
    };
    success(&check());
    let broken = device.replace("=> Phase.Busy", "=> Phase.Idle");
    p.write("controller.syl", &broken);
    let out = check();
    failure(&out);
    let data = report(&out);
    let errors = data["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{data}");
    let error = &errors[0];
    assert_eq!(error["code"], "E_MIDDLE_FSM_UNREACHABLE_STATE");
    for (location, expected) in [
        (&error["location"], ".Busy"),
        (&error["related"][0]["location"], "Phase.Idle"),
    ] {
        assert!(
            location["file"]
                .as_str()
                .unwrap()
                .ends_with("controller.syl")
        );
        let start = location["byte_start"].as_u64().unwrap() as usize;
        let end = location["byte_end"].as_u64().unwrap() as usize;
        assert_eq!(&broken[start..end], expected);
    }
}

#[test]
fn pipeline_alignment_diagnostic_points_to_the_sideband_and_its_shared_valid_path() {
    let p = TestProject::new();
    let source = include_str!("../../../../examples/mvp/aligned_pipeline.syl");
    let check = || {
        p.run(
            "",
            &[
                "check",
                "--no-std",
                "aligned.syl",
                "--diagnostics-format",
                "json",
            ],
        )
    };
    p.write("aligned.syl", source);
    success(&check());
    let broken = source.replace("out_tag := tag1", "out_tag := tag0");
    p.write("aligned.syl", &broken);
    let out = check();
    failure(&out);
    let data = report(&out);
    let errors = data["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{data}");
    let error = &errors[0];
    assert_eq!(error["code"], "E_MIDDLE_PIPELINE_LATENCY_MISMATCH");
    assert_eq!(error["related"].as_array().unwrap().len(), 2);
    for (location, expected) in [
        (&error["location"], "2"),
        (&error["related"][0]["location"], "out_tag"),
        (&error["related"][1]["location"], "valid"),
    ] {
        let start = location["byte_start"].as_u64().unwrap() as usize;
        let end = location["byte_end"].as_u64().unwrap() as usize;
        assert!(start >= broken.find("@pipeline(tag").unwrap());
        assert_eq!(&broken[start..end], expected);
    }
}
