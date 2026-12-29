use super::*;
use sha2::{Digest, Sha256};

const ROM: &str = r#"cell Rom(addr:in UInt<2>)->q:UInt<8>{
    @mem_init_file("firmware dir/words.hex") mem words:[4] UInt<8>
    q:=mem_read_comb(words,addr)
}
cell Unused(addr:in UInt<2>)->u:UInt<8>{
    @mem_init_file("missing.hex") mem bank:[4] UInt<8>
    u:=mem_read_comb(bank,addr)
}"#;
const IMAGE: &str = "firmware dir/words.hex";
const DATA: &str = "ff 00\n@2 55 a0 // known values\n";
const BUILD: &[&str] = &["build", "--top", "Rom", "Rom.syl", "--json"];

fn fixture() -> TestProject {
    let p = TestProject::new();
    p.write("Rom.syl", ROM);
    p.write(IMAGE, DATA);
    p
}

#[test]
fn build_preserves_relative_images_and_reports_only_selected_dependencies() {
    let p = fixture();
    let result = p.run("", BUILD);
    success(&result);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let hash = format!("{:x}", Sha256::digest(DATA));
    assert_eq!(
        report["memory_images"],
        json!([{"file":IMAGE,"sha256": hash}])
    );
    assert_eq!(report["filelist"], json!(["Rom.sv"]));
    let root = p.0.join("build");
    assert_eq!(fs::read_to_string(root.join(IMAGE)).unwrap(), DATA);
    assert!(
        fs::read_to_string(root.join("Rom.sv"))
            .unwrap()
            .contains(IMAGE)
    );

    fs::remove_file(p.0.join(IMAGE)).unwrap();
    let reread = p.run("", &["report", "--json"]);
    success(&reread);
    assert_eq!(reread.stdout, result.stdout);
    for name in [
        "../escape.hex",
        "/absolute.hex",
        "rom.sv",
        "REPORT.JSON",
        "x//y",
    ] {
        let mut invalid = report.clone();
        invalid["memory_images"][0]["file"] = json!(name);
        p.write("bad.json", &invalid.to_string());
        failure(&p.run("", &["report", "bad.json"]));
    }
}

#[test]
fn a_synthesized_rom_retains_its_values_after_the_bundle_moves() {
    if !synth_test::available("yosys", "-V") {
        return;
    }
    let p = fixture();
    let mut args = BUILD.to_vec();
    args[0] = "synth";
    success(&p.run("", &args));
    fs::remove_file(p.0.join(IMAGE)).unwrap();
    fs::rename(p.0.join("build"), p.0.join("elsewhere")).unwrap();
    let yosys = |args: &[&str]| {
        success(
            &Command::new("yosys")
                .current_dir(p.0.join("elsewhere"))
                .args(args)
                .output()
                .unwrap(),
        );
    };
    let check = "read_json netlist.json; sat -verify -set addr 0 -prove q 255; sat -verify -set addr 2 -prove q 85; sat -verify -set addr 3 -prove q 160";
    yosys(&["-q", "-p", check]);
    fs::remove_file(p.0.join("elsewhere/netlist.json")).unwrap();
    yosys(&["-q", "-s", "synth.ys"]);
    yosys(&["-q", "-p", check]);
}

#[test]
fn invalid_image_paths_and_aliases_never_replace_previous_outputs_or_inputs() {
    let p = fixture();
    let marker = p.write("build/Rom.sv", "previous build");
    for name in [
        "../words.hex",
        "/words.hex",
        "missing.hex",
        "netlist.json",
        "rom.sv",
    ] {
        if matches!(name, "netlist.json" | "rom.sv") {
            p.write(name, DATA);
        }
        p.write("Rom.syl", &ROM.replace(IMAGE, name));
        failure(&p.run("", BUILD));
        assert_eq!(fs::read_to_string(&marker).unwrap(), "previous build");
    }
    p.write("Rom.syl", ROM);
    fs::hard_link(p.0.join(IMAGE), p.0.join("build/interface.md")).unwrap();
    failure(&p.run("", BUILD));
    assert_eq!(fs::read_to_string(&marker).unwrap(), "previous build");
    assert_eq!(fs::read_to_string(p.0.join(IMAGE)).unwrap(), DATA);
    assert!(!p.0.join("build").join(IMAGE).exists());
}

#[cfg(unix)]
#[test]
fn image_directories_cannot_redirect_writes_outside_the_bundle() {
    let p = fixture();
    let other = p.write("elsewhere/words.hex", "private image");
    fs::create_dir(p.0.join("build")).unwrap();
    std::os::unix::fs::symlink(p.0.join("elsewhere"), p.0.join("build/firmware dir")).unwrap();
    failure(&p.run("", BUILD));
    assert_eq!(fs::read_to_string(other).unwrap(), "private image");
    assert!(!p.0.join("build/Rom.sv").exists());
}

fn read_rom(dir: &Path, file: &str) -> Vec<String> {
    fs::write(
        dir.join("bench_test.sv"),
        include_str!("build_image_bench_test.sv"),
    )
    .unwrap();
    success(
        &Command::new("iverilog")
            .current_dir(dir)
            .args([
                "-g2012",
                "-s",
                "bench",
                "-o",
                "rom_sim",
                file,
                "bench_test.sv",
            ])
            .output()
            .unwrap(),
    );
    let output = Command::new("vvp")
        .current_dir(dir)
        .arg("rom_sim")
        .output()
        .unwrap();
    success(&output);
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("word ").map(str::to_owned))
        .collect()
}

#[test]
fn sparse_reordered_and_overwritten_addresses_match_emitted_and_mapped_rom() {
    if !synth_test::available("yosys", "-V")
        || !synth_test::available("iverilog", "-V")
        || !synth_test::available("vvp", "-V")
    {
        return;
    }
    const FILE: &str = "F W/codes.hex";
    let p = TestProject::new();
    p.write("Rom.syl", &ROM.replace(IMAGE, FILE));
    let root = p.0.join("build");
    for (data, words) in [
        ("55 @3 aa @1 ff 00\n", ["55", "ff", "00", "aa"]),
        ("@3 aa @0 55 ff 00", ["55", "ff", "00", "aa"]),
        ("55 ff 00 aa @1 22", ["55", "22", "00", "aa"]),
        ("@3 aa @1 ff", ["xx", "ff", "xx", "aa"]),
        ("@1 00 @1 ff @3 aa @0 55", ["55", "ff", "xx", "aa"]),
        (
            "5_5 /* omit */ ff 00 // comment\n aa\n",
            ["55", "ff", "00", "aa"],
        ),
        ("x z ff ff", ["0x", "0z", "ff", "ff"]),
    ] {
        let input = p.write(FILE, data);
        success(&p.run(
            "",
            &["emit", "--top", "Rom", "Rom.syl", "--out", "original.sv"],
        ));
        let original = read_rom(&p.0, "original.sv");
        assert_eq!(original, words, "{data:?}");
        let out = p.run("", &["synth", "--top", "Rom", "Rom.syl", "--json"]);
        success(&out);
        assert_eq!(fs::read_to_string(&input).unwrap(), data);
        let published = fs::read(root.join(FILE)).unwrap();
        let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            summary["memory_images"][0]["sha256"],
            format!("{:x}", Sha256::digest(&published))
        );
        assert_eq!(read_rom(&root, "Rom.sv"), original, "{data:?}");
        success(
            &Command::new("yosys")
                .current_dir(&root)
                .args([
                    "-q",
                    "-p",
                    "read_json netlist.json; write_verilog -noattr mapped.sv",
                ])
                .output()
                .unwrap(),
        );
        let mapped = read_rom(&root, "mapped.sv");
        assert_eq!(mapped.len(), 4);
        // Synthesis may freely assign unknown bits. Every known nibble must agree.
        for (expected, actual) in original.iter().zip(&mapped) {
            assert_eq!(expected.len(), actual.len());
            for (a, b) in expected.chars().zip(actual.chars()) {
                if a.is_ascii_hexdigit() {
                    assert_eq!(a, b, "{data:?}, original {original:?}, mapped {mapped:?}");
                }
            }
        }
    }
}

#[test]
fn synthesis_normalizes_underscored_addresses_and_keeps_sparse_gaps() {
    if !synth_test::available("yosys", "-V") {
        return;
    }
    let p = fixture();
    p.write(IMAGE, "@0_3 aa @0_0 55 @0_3 ba");
    success(&p.run("", &["synth", "--top", "Rom", "Rom.syl"]));
    assert_eq!(
        fs::read_to_string(p.0.join("build").join(IMAGE)).unwrap(),
        "@0\n55\n@3\nba\n"
    );
}

#[test]
fn one_image_can_initialize_different_memory_widths_without_losing_known_bits() {
    if !synth_test::available("yosys", "-V") {
        return;
    }
    let p = TestProject::new();
    p.write(
        "Rom.syl",
        r#"
cell Rom(addr: in UInt<2>, q: out UInt<8>, w: out UInt<13>) {
    @mem_init_file("words.hex") mem narrow: [4] UInt<8>
    @mem_init_file("words.hex") mem wide: [4] UInt<13>
    q := mem_read_comb(narrow, addr)
    w := mem_read_comb(wide, addr)
}
"#,
    );
    p.write("words.hex", "@3 ff @0 x z ff\n");
    success(&p.run("", &["synth", "--top", "Rom", "Rom.syl"]));
    let root = p.0.join("build");
    assert_eq!(
        fs::read_to_string(root.join("words.hex")).unwrap(),
        "@0\n0x\n0z\nff\nff\n"
    );
    success(&Command::new("yosys").current_dir(&root)
        .args(["-q", "-p", "read_json netlist.json; sat -verify -set addr 0 -prove q[7:4] 0; sat -verify -set addr 1 -prove w[12:4] 0; sat -verify -set addr 2 -prove q 255; sat -verify -set addr 3 -prove w 255"])
        .output().unwrap());
    p.write("words.hex", "100");
    failure(&p.run("", &["synth", "--top", "Rom", "Rom.syl"]));
    assert_eq!(
        fs::read_to_string(root.join("words.hex")).unwrap(),
        "@0\n0x\n0z\nff\nff\n"
    );
}
