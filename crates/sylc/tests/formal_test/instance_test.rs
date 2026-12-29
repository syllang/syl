use super::*;

#[test]
fn proof_and_cover_harnesses_use_verified_instance_values() {
    let p = Project::new(
        r#"
cell Top<W:nat, ENABLE:bool=true>(clk:in Clock, x:in UInt<W>) -> hit: Bit {
    signal is_zero: Bit := x == 0
    hit := is_zero
    if ENABLE { assert(not (is_zero and not is_zero), "impossible") }
}
"#,
    );
    let saved = p.run(&[
        "instance",
        "--top",
        "Top",
        "--param",
        "W=8",
        "--out",
        "selected.json",
    ]);
    assert!(saved.status.success(), "{saved:?}");
    let input: Value = serde_json::from_str(&p.read("selected.json")).unwrap();
    for command in ["prove", "cover"] {
        let mut args = vec![command, "--instance", "selected.json", "--out-dir", command];
        if command == "cover" {
            args.extend(["--goal", "hit"]);
        }
        let generated = p.command(&args).env("PATH", p.0.path()).output().unwrap();
        let report = result(&generated, "missing_tool", false);
        assert_eq!(report["top"], input["top"]);
        assert_eq!(report["parameters"], json!({"W":8, "ENABLE":true}));
        let harness = p.read(&format!("{command}/harness.sv"));
        assert!(harness.contains("wire [7:0] x"));
        assert!(harness.contains(".W(8)") && harness.contains(".ENABLE(1'b1)"));
    }
}

#[test]
fn real_solver_and_replay_use_the_same_saved_boolean_and_width() {
    if !tools_available() {
        return;
    }
    let p = Project::new(
        r#"
cell Hold<W:nat=3,SAFE:bool=true>(
    clk: in Clock, rst: in Reset, x: in UInt<W>
) -> y: Bit {
    reg q: UInt<W> reset(rst, 0)
    next q := x
    signal hit: Bit := q == x
    y := hit
    if SAFE { assert(not (hit and not hit), "contradiction") }
    else { assert(hit, "payload changed") }
}
"#,
    );
    for (file, param) in [("good.json", "SAFE=true"), ("bad.json", "SAFE=false")] {
        let generated = p.run(&[
            "instance", "--top", "Hold", "--param", "W=8", "--param", param, "--out", file,
        ]);
        assert!(generated.status.success(), "{generated:?}");
    }
    let check = |instance, dir| {
        p.run(&[
            "prove",
            "--instance",
            instance,
            "--bmc",
            "--depth",
            "5",
            "--out-dir",
            dir,
        ])
    };
    let safe = result(&check("good.json", "safe"), "bounded", true);
    assert_eq!(safe["parameters"], json!({"W":8, "SAFE":true}));
    let unsafe_case = result(&check("bad.json", "bad"), "failed", false);
    assert_eq!(unsafe_case["parameters"], json!({"W":8,"SAFE":false}));
    let failure = &unsafe_case["native_replay"]["failure"];
    assert_eq!(failure["cycle"], 2);
    assert_eq!(failure["message"], "payload changed");
    let replay = |instance| {
        p.run(&[
            "replay",
            "--instance",
            instance,
            "--witness",
            "bad/counterexample.json",
        ])
    };
    let same = result(&replay("bad.json"), "reproduced", true);
    assert_eq!(&same["failure"], failure);
    let different = result(&replay("good.json"), "invalid", false);
    assert!(
        different["message"]
            .as_str()
            .unwrap()
            .contains("parameters")
    );
}
