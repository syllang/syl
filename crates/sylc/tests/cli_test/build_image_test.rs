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
