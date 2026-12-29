use super::*;
use sha2::{Digest, Sha256};

const INLINE: &str = r#"// 😀 Unicode offsets
cell Tap(x: in Bit) -> y: Bit {
    signal temp: Bit := x
    y := temp
}
cell Wrap(x: in Bit) -> y: Bit {
    let buffered = inplace Tap(x: x)
    y := buffered
}
cell Top(x: in Bit) -> y: Bit {
    let bridge = place Wrap(x: x)
    y := bridge
}
"#;

fn hash(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

fn slice<'a>(text: &'a str, location: &Value) -> &'a str {
    let start = location["start_byte"].as_u64().unwrap() as usize;
    let end = location["end_byte"].as_u64().unwrap() as usize;
    for (index, side) in [(start, "start"), (end, "end")] {
        let prefix = &text[..index];
        let line = prefix.matches('\n').count();
        let offset = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
        assert_eq!(
            location["range"][side],
            json!({"line": line, "character": offset})
        );
    }
    &text[start..end]
}

#[test]
fn combined_split_and_stdout_maps_reference_exact_output_text() {
    let project = TestProject::new();
    project.write("main.syl", INLINE);
    for (flags, layout) in [
        (vec!["--out-dir", "mapped #1"], "split"),
        (vec!["--out", "mapped #1.sv"], "combined"),
        (vec![], "combined"),
    ] {
        let mut args = vec![
            "emit",
            "--top",
            "main.Top",
            "main.syl",
            "--source-comments",
            "--diagnostics-format",
            "json",
            "--source-map",
            "map.json",
        ];
        args.extend_from_slice(&flags);
        let output = project.run(".", &args);
        success(&output);
        assert_eq!(report(&output)["diagnostics"], json!([]));
        let bytes = fs::read(project.0.join("map.json")).unwrap();
        let map: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(map["kind"], "syl.sourceMap");
        assert_eq!(map["schema_version"], 1);
        assert_eq!(map["layout"], layout);
        assert_eq!(map["top"], "Top");
        assert_eq!(map["source_comments"], true);
        assert_eq!(map["sources"][0]["sha256"], hash(INLINE.as_bytes()));
        let modules = map["modules"].as_array().unwrap();
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0]["canonical_path"], json!(["main", "Wrap"]));
        assert_eq!(modules[1]["name"], "Top");
        for module in modules {
            let content = if flags.is_empty() {
                assert!(module["uri"].is_null() && module["file"].is_null());
                String::from_utf8(output.stdout.clone()).unwrap()
            } else {
                assert!(output.stdout.is_empty());
                let path = Path::new(module["file"].as_str().unwrap());
                let uri = url::Url::parse(module["uri"].as_str().unwrap()).unwrap();
                assert_eq!(
                    uri.to_file_path().unwrap().canonicalize().unwrap(),
                    path.canonicalize().unwrap()
                );
                assert!(uri.as_str().contains("mapped%20%231"));
                fs::read_to_string(path).unwrap()
            };
            assert_eq!(module["sha256"], hash(content.as_bytes()));
            for symbol in module["symbols"].as_array().unwrap() {
                assert_eq!(symbol["generated"]["uri"], module["uri"]);
                assert_eq!(slice(&content, &symbol["generated"]), symbol["name"]);
                assert_eq!(symbol["source"]["uri"], map["sources"][0]["uri"]);
                assert!(!slice(INLINE, &symbol["source"]).is_empty());
            }
        }
        let local = modules[0]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == "buffered_temp")
            .unwrap();
        assert_eq!(local["source_name"], "temp");
        assert_eq!(local["width"], "1");
        assert_eq!(local["expansion_stack"][0]["callable"], "Tap");
        assert_eq!(local["expansion_stack"][0]["instance"], "buffered");
        let instance = modules[1]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["kind"] == "instance")
            .unwrap();
        assert_eq!(instance["target"], "Wrap");
        assert_eq!(instance["source_name"], "bridge");
        assert_eq!(instance["target_canonical_path"], json!(["main", "Wrap"]));
        assert_eq!(instance["external"], false);

        success(&project.run(".", &args));
        assert_eq!(fs::read(project.0.join("map.json")).unwrap(), bytes);
    }
}

#[test]
fn escaped_identifiers_map_to_their_raw_abi_names() {
    let project = TestProject::new();
    let input = r#"// Unicode offset 😀
cell module<parameter: nat = 4,>(input: in UInt<parameter>, output: out UInt<parameter>) {
    signal wire: UInt<parameter> := input
    output := wire
}
"#;
    project.write("main.syl", input);
    let output = project.run(
        ".",
        &[
            "emit",
            "--top",
            "main.module",
            "main.syl",
            "--source-comments",
            "--source-map",
            "map.json",
        ],
    );
    success(&output);
    let sv = String::from_utf8(output.stdout).unwrap();
    let map: Value =
        serde_json::from_slice(&fs::read(project.0.join("map.json")).unwrap()).unwrap();
    let module = &map["modules"][0];
    assert_eq!(module["name"], "syl_module");
    let symbols = module["symbols"].as_array().unwrap();
    for name in ["parameter", "input", "output", "wire"] {
        let symbol = symbols.iter().find(|s| s["name"] == name).unwrap();
        let generated = &symbol["generated"];
        assert_eq!(slice(&sv, generated), name);
        let start = generated["start_byte"].as_u64().unwrap() as usize;
        assert!(sv[..start].ends_with('\\'));
        assert_eq!(symbol["source_name"], name);
        if name != "parameter" {
            assert!(slice(input, &symbol["source"]).contains(name));
        }
    }
}

#[test]
fn colliding_generated_names_preserve_top_selection_and_instance_origins() {
    let project = TestProject::new();
    let input = include_str!("../support/generated_names_test.syl");
    project.write("main.syl", input);
    let args = [
        "emit",
        "--top",
        "Top",
        "main.syl",
        "--source-map",
        "map.json",
    ];
    let output = project.run(".", &args);
    success(&output);
    let rtl = String::from_utf8(output.stdout).unwrap();
    let bytes = fs::read(project.0.join("map.json")).unwrap();
    let map: Value = serde_json::from_slice(&bytes).unwrap();
    let modules = map["modules"].as_array().unwrap();
    assert_eq!(modules.len(), 3);
    let portably_named = modules
        .iter()
        .find(|m| m["canonical_path"] == json!(["main", "module"]))
        .unwrap()["name"]
        .as_str()
        .unwrap();
    assert_ne!(portably_named, "syl_module");
    assert_ne!(portably_named, "module");
    let top = modules.last().unwrap();
    assert_eq!(top["name"], "Top");
    let symbols = top["symbols"].as_array().unwrap();
    for (name, target, source) in [
        (
            "device_inst_2",
            portably_named,
            "place module(input: device_inst)",
        ),
        (
            "outer_device_inst_0",
            "syl_module",
            "place syl_module(input: input)",
        ),
    ] {
        let symbol = symbols.iter().find(|s| s["name"] == name).unwrap();
        assert_eq!(symbol["source_name"], "device");
        assert_eq!(symbol["target"], target);
        assert_eq!(slice(&rtl, &symbol["generated"]), name);
        assert_eq!(slice(input, &symbol["source"]), source);
    }
    for (selector, expected) in [
        ("module", portably_named),
        ("main.module", portably_named),
        (portably_named, portably_named),
        ("syl_module", "syl_module"),
    ] {
        let selected = project.run(".", &["emit", "--top", selector, "main.syl"]);
        success(&selected);
        let text = String::from_utf8(selected.stdout).unwrap();
        assert_eq!(text.matches("\nmodule ").count(), 1);
        assert!(text.contains(&format!("\nmodule {expected} (")), "{text}");
    }
    success(&project.run(".", &args));
    assert_eq!(fs::read(project.0.join("map.json")).unwrap(), bytes);
}

#[test]
fn map_and_rtl_files_share_preflight_and_never_overwrite_inputs() {
    let project = TestProject::new();
    let input = project.write("main.syl", CLEAN);
    fs::hard_link(&input, project.0.join("alias.json")).unwrap();
    let previous = project.write("sv/Top.sv", "untouched");
    let list = project.write("sv/filelist.f", "old list");
    let invalid = project.run(
        ".",
        &[
            "emit",
            "main.syl",
            "--out-dir",
            "sv",
            "--source-map",
            "sv",
            "--diagnostics-format",
            "json",
        ],
    );
    failure(&invalid);
    assert_eq!(report(&invalid)["diagnostics"][0]["code"], "E_IO");
    assert_eq!(fs::read_to_string(&previous).unwrap(), "untouched");
    assert_eq!(fs::read_to_string(&list).unwrap(), "old list");
    for args in [
        vec!["--source-map", "alias.json"],
        vec!["--source-map", "main.syl", "--out", "sv/Top.sv"],
        vec!["--source-map", "sv/Top.sv", "--out", "./sv/Top.sv"],
        vec!["--source-map", "sv/filelist.f", "--out-dir", "sv"],
        vec!["--source-map", "alias.json", "--out-dir", "sv"],
        vec!["--source-map", "sv/Top.sv", "--out-dir", "sv"],
    ] {
        let mut emit = vec![
            "emit",
            "main.syl",
            "--top",
            "Top",
            "--diagnostics-format",
            "json",
        ];
        emit.extend(args);
        let output = project.run(".", &emit);
        failure(&output);
        assert_eq!(report(&output)["diagnostics"][0]["code"], "E_CLI");
        assert_eq!(fs::read_to_string(&input).unwrap(), CLEAN);
        assert_eq!(fs::read_to_string(&previous).unwrap(), "untouched");
        assert_eq!(fs::read_to_string(&list).unwrap(), "old list");
    }
}

#[test]
fn map_is_available_without_top_or_source_comments_and_does_not_change_rtl() {
    let project = TestProject::new();
    project.write("main.syl", INLINE);
    let plain = project.run(".", &["emit", "main.syl"]);
    let mapped = project.run(".", &["--source-map", "check", "emit", "main.syl"]);
    success(&plain);
    success(&mapped);
    assert_eq!(mapped.stdout, plain.stdout);
    let map: Value = serde_json::from_slice(&fs::read(project.0.join("check")).unwrap()).unwrap();
    assert!(map["top"].is_null());
    assert_eq!(map["source_comments"], false);
    assert_eq!(map["modules"].as_array().unwrap().len(), 3);
}

#[test]
fn inserted_select_wires_keep_utf8_and_editor_offsets_in_generate_scopes() {
    let project = TestProject::new();
    let source = r#"/// Select a lane 🧩 before the generated declaration.
cell Tap(x: in UInt<2>) -> y: UInt<2> { y := x }
cell Top<ENABLE: bool = true>(x: in UInt<8>, i: in UInt<2>) -> y: UInt<2> {
    if ENABLE {
        let sampled = place Tap(x: x[i +: 2])
        y := sampled
    } else {
        y := x[i +: 2]
    }
}
"#;
    project.write("main.syl", source);
    let output = project.run(
        ".",
        &[
            "emit",
            "main.syl",
            "--top",
            "Top",
            "--source-map",
            "map.json",
            "--source-comments",
        ],
    );
    success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains('🧩'));
    let map: Value =
        serde_json::from_slice(&fs::read(project.0.join("map.json")).unwrap()).unwrap();
    let mut wires = vec![];
    let mut instance = None;
    for module in map["modules"].as_array().unwrap() {
        for symbol in module["symbols"].as_array().unwrap() {
            assert_eq!(slice(&text, &symbol["generated"]), symbol["name"]);
            if !symbol["source"].is_null() {
                assert!(!slice(source, &symbol["source"]).is_empty());
            }
            if symbol["kind"] == "temporary" {
                wires.push(symbol);
            } else if symbol["kind"] == "instance" {
                instance = Some(symbol);
            }
        }
    }
    assert_eq!(wires.len(), 2);
    let instance = instance.unwrap();
    assert_eq!(wires[0]["scope"], instance["scope"]);
    assert_ne!(wires[1]["scope"], instance["scope"]);
    assert!(slice(source, &instance["source"]).contains("place Tap"));
}
