use super::{TestProject, failure, fs, report, success};

#[test]
fn firmware_attribute_and_cli_overlay_are_applied_before_startup() {
    let t = TestProject::new();
    t.write(
        "Rom.syl",
        r#"cell Rom(clk:in Clock)->q:UInt<8>{
        @mem_init_file("fw.hex") mem words:[4] UInt<8>
        q:=mem_read_comb(words,2)
    }"#,
    );
    t.write("fw.hex", "ff 00\n@2 55 // known startup\n");
    let rtl = t.run("", &["emit", "Rom.syl"]);
    success(&rtl);
    assert!(String::from_utf8_lossy(&rtl.stdout).contains("initial $readmemh(\"fw.hex\", words);"));
    let args = ["sim", "Rom.syl", "--top", "Rom", "--cycles", "1"];
    let run = t.run("", &args);
    success(&run);
    assert!(String::from_utf8_lossy(&run.stdout).contains("q=01010101"));
    t.write("patch.hex", "@02 aA");
    let overlay = |arg| t.run("", &[&args[..], &["--mem-init", arg]].concat());
    let run = overlay("Rom.words=patch.hex");
    success(&run);
    assert!(String::from_utf8_lossy(&run.stdout).contains("q=10101010"));
    for spec in ["patch.hex", "words=missing.hex", "missing=patch.hex"] {
        failure(&overlay(spec));
    }
    for image in ["@4 aa", "@0 100", "/* missing", "@gg", "gg"] {
        t.write("patch.hex", image);
        failure(&overlay("words=patch.hex"));
    }
}

const CELLS: &str = r#"
cell Rom(clk: in Clock) -> q: UInt<8> {
    @mem_init_file("fw.hex") mem words: [4] UInt<8>
    q := mem_read_comb(words, 2)
}
cell Plain(a: in Bit, y: out Bit) { y := a }
"#;
const IMAGE: &str = "@2 a5\n";

#[test]
fn emit_protects_images_in_the_working_directory_before_writing_any_module() {
    let t = TestProject::new();
    t.write("syl.toml", "[paths]\nworkspace_roots = ['src']\n");
    t.write("src/design.syl", CELLS);
    let image = t.write("build/fw.hex", IMAGE);
    let previous = t.write("build/sv/Rom.sv", "previous");
    fs::hard_link(&image, t.0.join("build/list.f")).unwrap();
    for output in [
        &["--out", "fw.hex"][..],
        &["--out-dir", "sv", "--filelist", "list.f"],
    ] {
        let result = t.run(
            "build",
            &[
                &[
                    "emit",
                    "--diagnostics-format=json",
                    "--manifest",
                    "../syl.toml",
                ],
                output,
            ]
            .concat(),
        );
        failure(&result);
        let diagnostic = &report(&result)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_CLI", "{diagnostic}");
        assert!(diagnostic["message"].as_str().unwrap().contains("fw.hex"));
        assert_eq!(fs::read_to_string(&image).unwrap(), IMAGE);
        assert_eq!(fs::read_to_string(&previous).unwrap(), "previous");
        assert!(!t.0.join("build/sv/Plain.sv").exists());
    }
}

#[cfg(unix)]
#[test]
fn a_generated_module_cannot_follow_a_symlink_to_an_image() {
    let t = TestProject::new();
    t.write("design.syl", CELLS);
    let image = t.write("fw.hex", IMAGE);
    let previous = t.write("sv/Rom.sv", "previous");
    std::os::unix::fs::symlink("../fw.hex", t.0.join("sv/Plain.sv")).unwrap();
    let result = t.run(
        "",
        &[
            "emit",
            "design.syl",
            "--out-dir",
            "sv",
            "--diagnostics-format=json",
        ],
    );
    failure(&result);
    assert_eq!(report(&result)["diagnostics"][0]["code"], "E_CLI");
    assert_eq!(fs::read_to_string(image).unwrap(), IMAGE);
    assert_eq!(fs::read_to_string(previous).unwrap(), "previous");
    assert!(!t.0.join("sv/filelist.f").exists());
}

#[test]
fn emitting_rtl_does_not_require_future_firmware() {
    let t = TestProject::new();
    t.write("design.syl", CELLS);
    success(&t.run("", &["emit", "design.syl", "--out", "rtl.sv"]));
    assert!(
        fs::read_to_string(t.0.join("rtl.sv"))
            .unwrap()
            .contains("fw.hex")
    );
    success(&t.run(
        "",
        &["sim", "design.syl", "--top", "Plain", "--vcd", "ok.vcd"],
    ));
    let missing = t.run(
        "",
        &[
            "sim",
            "design.syl",
            "--top",
            "Rom",
            "--diagnostics-format=json",
        ],
    );
    failure(&missing);
    assert_eq!(report(&missing)["diagnostics"][0]["code"], "E_SIM");
    assert!(!t.0.join("fw.hex").exists());
}

#[test]
fn waveforms_protect_other_tops_and_all_overlays_including_superseded_values() {
    let t = TestProject::new();
    t.write("design.syl", CELLS);
    t.write("fw.hex", IMAGE);
    t.write("first=patch.hex", "@2 55");
    t.write("last.hex", "@2 00");
    let overlays = [
        "--mem-init",
        "words=first=patch.hex",
        "--mem-init",
        "words=last.hex",
    ];
    for (top, extra, path) in [
        ("Plain", &[][..], "fw.hex"),
        ("Rom", &overlays, "fw.hex"),
        ("Rom", &overlays, "first=patch.hex"),
        ("Rom", &overlays, "last.hex"),
    ] {
        let image = t.0.join(path);
        let contents = fs::read(&image).unwrap();
        for flag in ["--vcd", "--replay-vcd"] {
            let args = [
                &[
                    "sim",
                    "design.syl",
                    "--top",
                    top,
                    "--diagnostics-format=json",
                ],
                extra,
                &[flag, path],
            ]
            .concat();
            let result = t.run("", &args);
            failure(&result);
            let diagnostic = &report(&result)["diagnostics"][0];
            assert_eq!(diagnostic["code"], "E_SIM", "{diagnostic}");
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains("refers to input"),
                "{diagnostic}"
            );
            assert_eq!(fs::read(&image).unwrap(), contents);
        }
    }
}
