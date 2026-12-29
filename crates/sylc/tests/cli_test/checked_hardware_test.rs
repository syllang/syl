use super::{TestProject, failure, report, success};

fn check_binding_error(
    device: &str,
    top: &str,
    code: &str,
    primary: &str,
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
            (&error["location"], "top.syl", top, primary),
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
    let p = check_binding_error(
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
fn explicit_open_preserves_connected_outputs_and_return_values() {
    let p = TestProject::new();
    p.write(
        "device.syl",
        "cell Copy(a:in Bit, debug:out Bit, echo:out Bit) -> result:Bit {
            echo := not a
            debug := a
            result := a
        }",
    );
    p.write(
        "top.syl",
        "use device.Copy
        cell Top(d:in Bit, y:out Bit, z:out Bit) {
            let value = place Copy(debug: _, d, y)
            z := value
        }",
    );
    let output = p.run("", &["emit", "--no-std", "top.syl"]);
    success(&output);
    let rtl = String::from_utf8(output.stdout).unwrap();
    for port in [".debug()", ".a(d)", ".echo(y)", ".result(value)"] {
        assert_eq!(rtl.matches(port).count(), 1, "{rtl}");
    }
    assert!(!rtl.contains("wire _;"), "{rtl}");
    p.write(
        "drive.json",
        r#"[
        {"drive":{"d":0},"expect":{"y":1,"z":0}},
        {"drive":{"d":1},"expect":{"y":0,"z":1}}
    ]"#,
    );
    success(&p.run(
        "",
        &[
            "sim",
            "--no-std",
            "top.syl",
            "--top",
            "Top",
            "--stimulus",
            "drive.json",
        ],
    ));
}

#[test]
fn open_views_expand_each_output_pin_and_implicit_omissions_stay_absent() {
    let device =
        "interface Link<T> {data:T valid:Bit ready:Bit view send {out data out valid in ready}}
        extern cell Probe<W:nat=8>(clk:in Clock, tx:in [2] Link<UInt<W>>.send, unused:out Bit)";
    let top = "use device.Probe\ncell Top(c:in Clock){place Probe<_>(tx:_, c)}";
    let p = check_binding_error(
        device,
        top,
        "E_MIDDLE_INVALID_DISCONNECT",
        "_",
        "tx:in [2] Link<UInt<W>>.send",
    );
    p.write("device.syl", &device.replace(" in ready", ""));
    let output = p.run("", &["emit", "--no-std", "top.syl"]);
    success(&output);
    let rtl = String::from_utf8(output.stdout).unwrap();
    for port in [".clk(c)", ".tx_data()", ".tx_valid()"] {
        assert_eq!(rtl.matches(port).count(), 1, "{rtl}");
    }
    for absent in [".unused(", ".tx_ready(", ".tx("] {
        assert!(!rtl.contains(absent), "{rtl}");
    }
}

#[test]
fn a_signal_named_underscore_still_connects_a_real_wire() {
    let p = TestProject::new();
    p.write(
        "top.syl",
        "cell Gate(q:out Bit){q:=1}
         cell Top()->y:Bit{signal _:Bit place Gate(q:_) y:=_}",
    );
    let output = p.run("", &["emit", "--no-std", "top.syl"]);
    success(&output);
    let rtl = String::from_utf8(output.stdout).unwrap();
    assert!(rtl.contains(".q(_)"), "{rtl}");
    assert!(rtl.contains("assign y = _;"), "{rtl}");
}

#[test]
fn an_imported_map_never_captures_the_callers_same_named_port() {
    let device = "interface Link<T> { data:T view watch { in data } }
        map act(this s:Link<Bit>.watch, b:Bit)->Bit = s.data and b";
    let top = "use device.Link\nuse device.act
        cell Top(v:in Link<Bit>.watch, x:in Bit, b:in Bit)->y:Bit { y := act(v) }";
    let p = check_binding_error(device, top, "E_MIDDLE_MISSING_ARGUMENT", "act", "b:Bit");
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
