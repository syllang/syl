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
