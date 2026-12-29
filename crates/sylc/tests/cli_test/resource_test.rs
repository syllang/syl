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
