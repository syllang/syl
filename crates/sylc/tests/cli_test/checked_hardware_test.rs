use super::{TestProject, failure, report, success};

fn check_missing_binding(
    device: &str,
    top: &str,
    code: &str,
    callee: &str,
    parameter: &str,
) -> TestProject {
    let p = TestProject::new();
    p.write("device.syl", device);
    p.write("top.syl", top);
    for mode in ["check", "emit", "sim"] {
        let mut args = vec![mode, "--no-std", "--diagnostics-format=json", "top.syl"];
        if mode == "sim" {
            args.extend(["--top", "Top"]);
        }
        let result = p.run("", &args);
        failure(&result);
        let data = report(&result);
        let errors = data["diagnostics"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{data}");
        let error = &errors[0];
        assert_eq!(error["code"], code, "{data}");
        for (location, file, source, expected) in [
            (&error["location"], "top.syl", top, callee),
            (
                &error["related"][0]["location"],
                "device.syl",
                device,
                parameter,
            ),
        ] {
            assert!(location["file"].as_str().unwrap().ends_with(file));
            let start = location["byte_start"].as_u64().unwrap() as usize;
            let end = location["byte_end"].as_u64().unwrap() as usize;
            assert_eq!(&source[start..end], expected);
        }
    }
    p
}

#[test]
fn missing_placed_input_stops_check_emission_and_simulation_at_the_call() {
    let device = "cell Add(a: in UInt<8>, b: in UInt<8>) -> sum: UInt<8> { sum := a + b }";
    let top = "use device.Add\ncell Top(x: in UInt<8>) -> y: UInt<8> {
        let value = place Add(a: x)
        y := value
    }";
    let p = check_missing_binding(
        device,
        top,
        "E_MIDDLE_MISSING_INPUT",
        "Add",
        "b: in UInt<8>",
    );
    p.write("top.syl", &top.replace("a: x", "a: x, b: x"));
    p.write("drive.json", r#"[{"drive":{"x":7},"expect":{"y":14}}]"#);
    success(&p.run(
        "",
        &["sim", "top.syl", "--top", "Top", "--stimulus", "drive.json"],
    ));
}

#[test]
fn an_imported_map_never_captures_the_callers_same_named_port() {
    let device = "interface Link<T> { data:T view watch { in data } }
        map act(this s:Link<Bit>.watch, b:Bit)->Bit = s.data and b";
    let top = "use device.Link\nuse device.act
        cell Top(v:in Link<Bit>.watch, x:in Bit, b:in Bit)->y:Bit { y := act(v) }";
    let p = check_missing_binding(device, top, "E_MIDDLE_MISSING_ARGUMENT", "act", "b:Bit");
    p.write("top.syl", &top.replace("act(v)", "act(v, b:x)"));
    p.write(
        "drive.json",
        r#"[
        {"drive":{"v_data":1,"x":1,"b":0},"expect":{"y":1}},
        {"drive":{"v_data":1,"x":0,"b":1},"expect":{"y":0}}
    ]"#,
    );
    success(&p.run(
        "",
        &["sim", "top.syl", "--top", "Top", "--stimulus", "drive.json"],
    ));
}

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
