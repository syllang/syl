use super::*;

const DECLARED: &str = "fw_test.hex";
const CONFIGURED: &str = "images/image_test.hex";
const REPLACEMENT: &str = "images/alternate_test.hex";
const OVERRIDE: &[&str] = &["--resource", "fw_test.hex=../images/alternate_test.hex"];
const CONFIGURED_IMAGE: &str = "5a\n01\n";
const OVERRIDE_IMAGE: &str = "a5\n01\n";

fn image_project() -> TestProject {
    let p = TestProject::new();
    p.write(
        "src/dut_test.syl",
        r#"cell Rom(clk:in Clock) -> q: UInt<8> {
        @mem_init_file("fw_test.hex")
        mem bank: [2] UInt<8>
        q := mem_read_comb(bank,0)
    }"#,
    );
    p.write(
        "project_test.toml",
        r#"schema_version=1
[paths]
workspace_roots=["src"]
[resources."fw_test.hex"]
path="images/image_test.hex"
"#,
    );
    p.write(CONFIGURED, CONFIGURED_IMAGE);
    p.write(REPLACEMENT, OVERRIDE_IMAGE);
    p.write("sender/fw_test.hex", "00");
    p.write("receiver/fw_test.hex", "00");
    p.write(
        "plan_test.json",
        &json!({
            "schema_version":1, "top":"Rom","clocks":{"clk":{"period":1}},
            "steps":[{"expect":{"q":0}}]
        })
        .to_string(),
    );
    p
}

fn with_image(p: &TestProject, extra: &[&str]) -> Value {
    let out = p.run(
        "sender",
        &[
            &[
                "test",
                "--manifest",
                "../project_test.toml",
                "--plan",
                "../plan_test.json",
                "--case-out",
                "../case_test.json",
                JSON,
            ][..],
            extra,
        ]
        .concat(),
    );
    assert_eq!(
        report(&out)["diagnostics"][0]["code"],
        "E_TEST_EXPECT",
        "{out:?}"
    );
    read(p, "case_test.json")
}

#[test]
fn export_pins_the_actual_loaded_image_and_protects_both_paths() {
    let p = image_project();
    let from_manifest = with_image(&p, &[]);
    let from_override = with_image(&p, OVERRIDE);
    for (doc, source, path, image, value) in [
        (
            &from_manifest,
            "manifest",
            CONFIGURED,
            CONFIGURED_IMAGE,
            "01011010",
        ),
        (
            &from_override,
            "override",
            REPLACEMENT,
            OVERRIDE_IMAGE,
            "10100101",
        ),
    ] {
        assert_eq!(
            doc["instance"]["resources"],
            json!([{
                "declared":DECLARED,"source":source,"path":path,
                "sha256":format!("{:x}",Sha256::digest(image)),
            }])
        );
        assert_eq!(doc["expected"]["observed"], value);
        let out = p.run(
            "sender",
            &[
                &[
                    "test",
                    "--manifest",
                    "../project_test.toml",
                    "--plan",
                    "../plan_test.json",
                    "--case-out",
                    &format!("../{path}"),
                    JSON,
                ][..],
                OVERRIDE,
            ]
            .concat(),
        );
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(fs::read_to_string(p.0.join(path)).unwrap(), image);
    }
    assert_ne!(
        from_manifest["memory_sha256"],
        from_override["memory_sha256"]
    );
}

fn replay_image(p: &TestProject, extra: &[&str], status: &str) -> Output {
    let out = p.run(
        "receiver",
        &[
            &[
                "replay",
                "--manifest",
                "../project_test.toml",
                "--case",
                "../case_test.json",
                "--json",
                JSON,
            ][..],
            extra,
        ]
        .concat(),
    );
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(doc["status"], status, "{out:?}");
    if status == "reproduced" {
        success(&out);
    } else {
        assert_eq!(out.status.code(), Some(1));
        if status == "input_mismatch" {
            let d = &report(&out)["diagnostics"][0];
            assert_eq!(d["code"], "E_REPLAY_MISMATCH");
            assert_eq!(d["location"]["start_line"], 2, "{d}");
        }
    }
    out
}

#[test]
fn manifest_image_pins_survive_decoys_and_reject_changes_even_to_comments() {
    let p = image_project();
    with_image(&p, &[]);
    replay_image(&p, &[], "reproduced");
    p.write(CONFIGURED, "5a\n01 // same words in a changed file\n");
    let out = replay_image(&p, &["--compare-source"], "input_mismatch");
    assert!(String::from_utf8_lossy(&out.stderr).contains("SHA-256 mismatch"));
    fs::remove_file(p.0.join(CONFIGURED)).unwrap();
    replay_image(&p, &[], "input_mismatch");
}

#[test]
fn caller_must_reselect_override_and_may_never_overwrite_it() {
    let p = image_project();
    with_image(&p, OVERRIDE);
    let out = replay_image(&p, &[], "input_mismatch");
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing explicit resource override"));
    replay_image(&p, OVERRIDE, "reproduced");
    fs::hard_link(p.0.join(REPLACEMENT), p.0.join("receiver/alias_test.hex")).unwrap();
    for flag in ["--vcd", "--stimulus-out"] {
        let out = replay_image(&p, &[OVERRIDE, &[flag, "alias_test.hex"]].concat(), "error");
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(
            fs::read_to_string(p.0.join(REPLACEMENT)).unwrap(),
            OVERRIDE_IMAGE
        );
    }
    p.write(REPLACEMENT, "a5\n02\n");
    replay_image(&p, OVERRIDE, "input_mismatch");
}

#[test]
fn trace_rejects_a_different_memory_image_even_if_the_failed_output_is_unchanged() {
    let p = image_project();
    let original = with_image(
        &p,
        &[OVERRIDE, &["--failure-vcd", "../failure_test.vcd"]].concat(),
    );
    replay_image(
        &p,
        &[OVERRIDE, &["--vcd", "replay_test.vcd"]].concat(),
        "reproduced",
    );
    let query = || {
        p.run(
            "receiver",
            &[
                OVERRIDE,
                &[
                    "trace",
                    "--manifest",
                    "../project_test.toml",
                    "--case",
                    "../case_test.json",
                    "--vcd",
                    "../failure_test.vcd",
                    "--compare",
                    "replay_test.vcd",
                    "--clock",
                    "Rom.clk",
                    "--json",
                    JSON,
                ],
            ]
            .concat(),
        )
    };
    let valid = query();
    success(&valid);
    let evidence: Value = serde_json::from_slice(&valid.stdout).unwrap();
    assert_eq!(evidence["status"], "matched_samples");
    assert_eq!(
        evidence["replay"]["memory_sha256"],
        original["memory_sha256"]
    );
    assert_eq!(evidence["expectation"]["observed"], "10100101");
    // The probe always reads word zero. Change only word one.
    p.write(REPLACEMENT, "a5\n02\n");
    let stale = query();
    failure(&stale);
    assert!(stale.stdout.is_empty());
    assert_eq!(
        report(&stale)["diagnostics"][0]["code"],
        "E_REPLAY_MISMATCH"
    );
    let changed = with_image(&p, OVERRIDE);
    assert_eq!(changed["expected"], original["expected"]);
    assert_ne!(changed["memory_sha256"], original["memory_sha256"]);
}
