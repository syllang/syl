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
