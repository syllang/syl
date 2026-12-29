use super::*;
use sha2::{Digest, Sha256};

const SOURCE: &str = r#"cell Rom(clk:in Clock) -> q: UInt<8> {
    @mem_init_file("fw.hex")
    mem words: [4] UInt<8>
    q := mem_read_comb(words,2)
}
cell Other(clk:in Clock) -> q: UInt<8> {
    @mem_init_file("unused.hex") mem data:[1] UInt<8>
    q := mem_read_comb(data,0)
}"#;
const IMAGE: &str = "@2 5a // pinned bytes\r\n";
const SIM: &[&str] = &[
    "sim",
    "--manifest",
    "../syl.toml",
    "--top",
    "Rom",
    "--cycles",
    "1",
];
const JSON: &str = "--diagnostics-format=json";

fn digest(image: &str) -> String {
    format!("{:x}", Sha256::digest(image))
}

fn fixture(pinned: bool) -> TestProject {
    let p = TestProject::new();
    let pin = if pinned {
        format!("sha256 = '{}'", digest(IMAGE))
    } else {
        String::new()
    };
    p.write(
        "syl.toml",
        &format!(
            r#"schema_version=1
[paths]
workspace_roots=["src"]
[resources."fw.hex"]
path="images/real fw.hex"
{pin}
[resources."unused.hex"]
path="images/future.hex"
"#
        ),
    );
    p.write("src/design.syl", SOURCE);
    p.write("images/real fw.hex", IMAGE);
    p.write("first/fw.hex", "@2 01");
    p.write("second/fw.hex", "@2 02");
    p
}

fn image_failure(result: &Output, path: &str) -> String {
    failure(result);
    let info = report(result);
    let d = &info["diagnostics"][0];
    assert_eq!(d["code"], "E_RESOURCE", "{d}");
    assert_eq!(d["location"]["start_line"], 2, "{d}");
    let message = d["message"].as_str().unwrap();
    assert!(message.contains(path) && message.contains("fw.hex"), "{d}");
    message.into()
}

#[test]
fn project_images_and_saved_instances_ignore_working_directory_decoys() {
    let p = fixture(true);
    let out = p.run(
        "first",
        &["instance", "--top", "Rom", "--out", "../rom.json"],
    );
    success(&out);
    let instance: Value = serde_json::from_slice(&fs::read(p.0.join("rom.json")).unwrap()).unwrap();
    assert_eq!(
        instance["resources"],
        json!([{
            "declared":"fw.hex","source":"manifest","path":"images/real fw.hex","sha256":digest(IMAGE)
        }])
    );
    for cwd in ["first", "second"] {
        let direct = p.run(cwd, SIM);
        success(&direct);
        assert!(String::from_utf8_lossy(&direct.stdout).contains("q=01011010"));
        let saved = p.run(cwd, &["sim", "--instance", "../rom.json", "--cycles", "1"]);
        success(&saved);
        assert!(String::from_utf8_lossy(&saved.stdout).contains("q=01011010"));
    }
    let plan = json!({"schema_version":1,"top":"Rom","clocks":{"clk":{"period":1}},
        "steps":[{"expect":{"q":90}}]});
    p.write("plan.json", &plan.to_string());
    success(&p.run("second", &["test", "--plan", "../plan.json"]));
}

#[test]
fn trace_uses_the_verified_image_and_rejects_a_decoy_before_linking() {
    let p = fixture(true);
    success(&p.run(
        "first",
        &["instance", "--top", "Rom", "--out", "../rom.json"],
    ));
    success(&p.run("first", &[SIM, &["--vcd", "../rom.vcd"]].concat()));
    let instance: Value = serde_json::from_slice(&fs::read(p.0.join("rom.json")).unwrap()).unwrap();
    let top = instance["top"].as_str().unwrap();
    let run = |extra: &[&str]| {
        p.run(
            "second",
            &[&["trace", "--vcd", "../rom.vcd", "--json", JSON][..], extra].concat(),
        )
    };
    let linked = run(&["--instance", "../rom.json", "--signal", &format!("{top}.q")]);
    success(&linked);
    let data: Value = serde_json::from_slice(&linked.stdout).unwrap();
    assert_eq!(data["vcd"]["provenance"]["status"], "verified");
    assert_eq!(data["signals"][0]["value"], "01011010");
    let bad = run(&[
        "--top",
        "Rom",
        "--signal",
        "Rom.q",
        "--resource",
        "fw.hex=fw.hex",
    ]);
    image_failure(&bad, "second");
    assert!(bad.stdout.is_empty());
    p.write("second/copy.hex", IMAGE);
    success(&run(&[
        "--top",
        "Rom",
        "--signal",
        "Rom.q",
        "--resource",
        "fw.hex=copy.hex",
    ]));
    failure(&run(&["--resource", "fw.hex=copy.hex"]));
    // A typo must be diagnosed before consulting the now missing default image.
    fs::remove_file(p.0.join("images/real fw.hex")).unwrap();
    let typo = run(&["--top", "Rom", "--resource", "fW.hex=copy.hex"]);
    failure(&typo);
    assert!(typo.stdout.is_empty());
    let message = report(&typo)["diagnostics"][0]["message"].to_string();
    assert!(
        message.contains("fW.hex") && message.contains("not declared"),
        "{message}"
    );
}

#[test]
fn pinned_override_and_memory_overlay_cannot_hide_a_missing_or_wrong_file() {
    let p = fixture(true);
    let result = p.run(
        "first",
        &[SIM, &["--resource", "fw.hex=fw.hex", JSON]].concat(),
    );
    let message = image_failure(&result, "first");
    assert!(message.contains(&digest(IMAGE)) && message.contains(&digest("@2 01")));
    fs::remove_file(p.0.join("images/real fw.hex")).unwrap();
    let result = p.run(
        "first",
        &[SIM, &["--mem-init", "words=fw.hex", JSON]].concat(),
    );
    image_failure(&result, "real fw.hex");
    p.write("first/moved.hex", IMAGE);
    let result = p.run(
        "first",
        &[
            SIM,
            &[
                "--resource",
                "fw.hex=moved.hex",
                "--mem-init",
                "words=fw.hex",
            ],
        ]
        .concat(),
    );
    success(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("q=00000001"));
}

#[test]
fn unpinned_override_is_recorded_but_never_reopened_from_untrusted_json() {
    let p = fixture(false);
    let args = [
        "--resource",
        "fw.hex=fw.hex",
        "instance",
        "--top",
        "Rom",
        "--out",
        "../selected.json",
    ];
    success(&p.run("second", &args));
    let instance: Value =
        serde_json::from_slice(&fs::read(p.0.join("selected.json")).unwrap()).unwrap();
    assert_eq!(
        instance["resources"],
        json!([{
            "declared":"fw.hex","source":"override","path":"second/fw.hex","sha256":digest("@2 02")
        }])
    );
    let saved = ["sim", "--instance", "../selected.json", JSON];
    failure(&p.run("first", &saved));
    let args = [&saved[..], &["--resource", "fw.hex=../second/fw.hex"]].concat();
    let out = p.run("first", &args);
    success(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("q=00000010"));
    p.write("second/fw.hex", "@2 03");
    assert!(image_failure(&p.run("first", &args), "second").contains("SHA-256 mismatch"));
}

#[test]
fn errors_preserve_the_attribute_path_and_never_replace_protected_images() {
    let p = fixture(false);
    let previous = p.write("first/wave.vcd", "old waveform");
    for (contents, reason) in [
        ("@4 12", "address"),
        ("@2 gg", "digit"),
        ("@2 100", "width"),
    ] {
        p.write("images/real fw.hex", contents);
        let result = p.run("first", &[SIM, &["--vcd", "wave.vcd", JSON]].concat());
        assert!(image_failure(&result, "real fw.hex").contains(reason));
        assert_eq!(fs::read_to_string(&previous).unwrap(), "old waveform");
    }
    let src = p.write("images/real fw.hex", IMAGE);
    fs::hard_link(&src, p.0.join("first/alias.vcd")).unwrap();
    failure(&p.run("first", &[SIM, &["--vcd", "alias.vcd"]].concat()));
    failure(&p.run("first", &["instance", "--top", "Rom", "--out", "alias.vcd"]));
    assert_eq!(fs::read_to_string(src).unwrap(), IMAGE);
    let replacement = p.write("first/replacement.hex", "@2 7d");
    failure(
        &p.run(
            "first",
            &[
                SIM,
                &[
                    "--resource",
                    "fw.hex=replacement.hex",
                    "--vcd",
                    "replacement.hex",
                ],
            ]
            .concat(),
        ),
    );
    assert_eq!(fs::read_to_string(replacement).unwrap(), "@2 7d");
}

#[test]
fn misplaced_duplicate_and_unknown_overrides_are_rejected() {
    let p = fixture(false);
    for spec in ["fw.hex", "fw.hex=", "=fw.hex", "unused.hex=fw.hex"] {
        failure(&p.run("first", &[SIM, &["--resource", spec]].concat()));
    }
    failure(&p.run("first", &["check", "--resource", "fw.hex=fw.hex"]));
    failure(&p.run("first", &["fmt", "--resource", "fw.hex=fw.hex"]));
    let result = p.run(
        "first",
        &[
            &["--resource", "fw.hex=fw.hex"][..],
            SIM,
            &["--resource", "fw.hex=fw.hex"],
        ]
        .concat(),
    );
    failure(&result);
    assert!(String::from_utf8_lossy(&result.stderr).contains("duplicate resource override"));
}

#[test]
fn invalid_resource_names_are_rejected_before_any_missing_default_lookup() {
    let p = TestProject::new();
    p.write("design.syl", SOURCE);
    p.write("new.hex", IMAGE);
    p.write(
        "plan.json",
        r#"{"schema_version":1,"top":"Rom","steps":[{"expect":{"q":90}}]}"#,
    );
    for command in [["sim", "--top", "Rom"], ["test", "--plan", "plan.json"]] {
        for wrong in ["typo.hex=new.hex", "unused.hex=new.hex"] {
            let output = p.run(
                "",
                &[&command[..], &["design.syl", "--resource", wrong, JSON]].concat(),
            );
            failure(&output);
            let diagnostic = &report(&output)["diagnostics"][0];
            assert_eq!(diagnostic["code"], "E_CLI", "{diagnostic}");
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("not declared"),
                "{diagnostic}"
            );
        }
    }
}

#[test]
fn build_stages_original_bytes_under_the_declared_rtl_name_in_each_directory() {
    let p = fixture(true);
    success(&p.run("", &["instance", "--top", "Rom", "--out", "selected.json"]));
    for cwd in ["first", "second"] {
        let output = p.run(cwd, &["build", "--instance", "../selected.json", "--json"]);
        success(&output);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report["memory_images"],
            json!([{"file":"fw.hex","sha256":digest(IMAGE)}])
        );
        let bundle = p.0.join(cwd).join("build");
        assert_eq!(fs::read(bundle.join("fw.hex")).unwrap(), IMAGE.as_bytes());
        assert!(
            fs::read_to_string(bundle.join("Rom.sv"))
                .unwrap()
                .contains("$readmemh(\"fw.hex\", words)")
        );
        assert!(!bundle.join("unused.hex").exists());
    }
    for file in [
        "fw.hex",
        "Rom.sv",
        "filelist.f",
        "interface.md",
        "report.json",
    ] {
        assert_eq!(
            fs::read(p.0.join("first/build").join(file)).unwrap(),
            fs::read(p.0.join("second/build").join(file)).unwrap(),
            "{file}"
        );
    }
}

#[test]
fn missing_invalid_or_replaced_images_fail_before_packaging_or_synthesis() {
    let p = fixture(true);
    let marker = p.write("first/build/report.json", "previous");
    for command in ["build", "synth"] {
        let args = [command, "--top", "Rom", JSON];
        let wrong = p.run(
            "first",
            &[&args[..], &["--resource", "fw.hex=fw.hex"]].concat(),
        );
        assert!(image_failure(&wrong, "first").contains("SHA-256 mismatch"));
        let missing = p.run(
            "first",
            &[&args[..], &["--resource", "fw.hex=absent.hex"]].concat(),
        );
        image_failure(&missing, "absent.hex");
        assert_eq!(fs::read_to_string(&marker).unwrap(), "previous");
        assert!(!p.0.join("first/build/Rom.sv").exists());
    }
    let p = fixture(false);
    for command in ["build", "synth"] {
        for (image, reason) in [("@2 gg", "digit"), ("@2 100", "width"), ("@4 0", "address")] {
            p.write("images/real fw.hex", image);
            let failure = p.run("first", &[command, "--top", "Rom", JSON]);
            assert!(image_failure(&failure, "real fw.hex").contains(reason));
            assert!(!p.0.join("first/build").exists());
        }
    }
}

#[test]
fn open_templates_check_syntax_and_concrete_instances_check_selected_dimensions() {
    let p = fixture(false);
    let src = SOURCE
        .replace("cell Rom(", "cell Rom<W:nat,>(")
        .replace("UInt<8>", "UInt<W>");
    p.write("src/design.syl", src.split("cell Other").next().unwrap());
    let args = ["build", "--top", "Rom", JSON];
    p.write("images/real fw.hex", "malformed");
    image_failure(&p.run("first", &args), "real fw.hex");
    p.write("images/real fw.hex", "@2 100");
    success(&p.run("first", &args));
    let narrow = p.run("first", &[&args[..], &["--param", "W=8"]].concat());
    assert!(image_failure(&narrow, "real fw.hex").contains("width"));
    success(&p.run("first", &[&args[..], &["--param", "W=9"]].concat()));
}

#[test]
fn build_protects_mapped_superseded_and_unused_images_from_output_aliases() {
    let p = fixture(false);
    let marker = p.write("first/build/Rom.sv", "previous");
    p.write("images/future.hex", "unused");
    for name in ["images/real fw.hex", "images/future.hex", "second/fw.hex"] {
        let input = p.0.join(name);
        let before = fs::read(&input).unwrap();
        let alias = p.0.join("first/build/report.json");
        fs::hard_link(&input, &alias).unwrap();
        failure(&p.run(
            "first",
            &[
                "build",
                "--top",
                "Rom",
                "--resource",
                "fw.hex=../second/fw.hex",
            ],
        ));
        assert_eq!(fs::read(&input).unwrap(), before);
        assert_eq!(fs::read_to_string(&marker).unwrap(), "previous");
        fs::remove_file(alias).unwrap();
    }
}

#[test]
fn synthesis_canonicalizes_the_verified_selection_and_reports_staged_bytes() {
    if !synth_test::available("yosys", "-V") {
        return;
    }
    let p = fixture(false);
    let out = p.run(
        "first",
        &[
            "synth",
            "--top",
            "Rom",
            "--resource",
            "fw.hex=../second/fw.hex",
            "--json",
        ],
    );
    success(&out);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let bundle = p.0.join("first/build");
    let staged = fs::read_to_string(bundle.join("fw.hex")).unwrap();
    assert_eq!(staged, "@2\n2\n");
    assert_eq!(
        report["memory_images"],
        json!([{"file":"fw.hex","sha256":digest(&staged)}])
    );
    assert_eq!(
        fs::read_to_string(p.0.join("second/fw.hex")).unwrap(),
        "@2 02"
    );
    success(
        &Command::new("yosys")
            .current_dir(bundle)
            .args(["-q", "-p", "read_json netlist.json; sat -verify -prove q 2"])
            .output()
            .unwrap(),
    );
}
