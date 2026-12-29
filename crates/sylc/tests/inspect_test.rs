#[path = "inspect_test/focus_test.rs"]
mod focus_test;

#[path = "inspect_test/pages_test.rs"]
mod pages_test;

#[path = "support/installed_test.rs"]
mod installed_test;

#[path = "inspect_test/stream_test.rs"]
mod stream_test;

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use syl_session::{AnalysisHost, ProjectConfig};
use syl_sim::{ParamValue, SimDesign};
use tempfile::tempdir;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(cwd)
        .arg("inspect")
        .args(args)
        .output()
        .unwrap()
}

fn request(cwd: &Path, args: &[&str]) -> Output {
    let mut flags = vec!["--json", "--diagnostics-format=json"];
    flags.extend(args);
    run(cwd, &flags)
}

fn report(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let diagnostics: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(diagnostics, json!({"schema_version":1,"diagnostics":[]}));
    let data: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(data["schema_version"], 1);
    data
}

fn failure(cwd: &Path, args: &[&str]) -> Value {
    let output = request(cwd, args);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    let diagnostics: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(diagnostics["schema_version"], 1);
    diagnostics["diagnostics"][0].clone()
}

fn signal<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

const GENERATED: &str = r#"// 🚀
cell Item(clk: in Clock, rst: in Reset<Async, ActiveLow>, i: in Bit) -> y: Bit {
    reg q: Bit reset(rst, 0)
    next q := i
    y := q
}
cell Wrap(clk: in Clock, rst: in Reset<Async, ActiveLow>, i: in Bit) -> y: Bit {
    let sub = place Item(clk, rst, i)
    y := sub
}
cell Top<N: nat = 2, ENABLE: bool = true,>(clk: in Clock, rst: in Reset<Async, ActiveLow>, i: in [N] Bit) -> y: [N] Bit {
    if ENABLE {
        let slots = for j in 0..N { inplace Wrap(clk, rst, i[j]) }
    }
    y := i
}
"#;

#[test]
fn generated_instances_keep_paths_reset_configuration_and_source_locations() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let source = GENERATED.replace('\n', "\r\n");
    fs::write(root.join("design.syl"), &source).unwrap();
    let args = [
        "design.syl",
        "--top",
        "Top",
        "--signal",
        "gen_if_0.slots[1].sub.q",
    ];
    let first = request(root, &args);
    let data = report(&first);
    assert_eq!(first.stdout, request(root, &args).stdout);
    let id = "Top.gen_if_0.slots[1].sub.q";
    assert_eq!(data["selected"], id);
    assert_eq!(data["signals"].as_array().unwrap().len(), 1);
    assert_eq!(
        data["hierarchy"][0]["parameters"],
        json!({"ENABLE":true,"N":"2"})
    );
    assert_eq!(data["hierarchy"][3]["kind"], "inline");
    assert_eq!(data["hierarchy"][4]["parent"], "Top.gen_if_0.slots[1]");
    let q = signal(&data, id);
    assert_eq!(
        q["reset"],
        json!({"signal":"Top.rst","mode":"async","polarity":"active_low"})
    );
    assert_eq!(q["latency"], json!({"cycles":1,"reason":null}));
    assert_eq!(q["clocks"], json!(["Top.clk"]));
    let driver = q["drivers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["role"] == "data")
        .unwrap();
    let site = &driver["source"];
    assert_eq!(site["range"]["start"], json!({"line":3,"character":4}));
    let byte = |field: &str| site[field].as_u64().unwrap() as usize;
    assert_eq!(&source[byte("byte_start")..byte("byte_end")], "next q := i");
    assert!(site["uri"].as_str().unwrap().ends_with("/design.syl"));
    assert_eq!(data["paths"][0]["stop"], "sequential");
    assert_eq!(data["paths"][0]["signals"], json!([id]));
    assert_eq!(data["truncated"], false);
    let text = run(root, &args);
    assert!(text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    for expected in [
        id,
        "clocks Top.clk",
        "reset Top.rst (async active low)",
        "structural latency 1 cycle",
        "driver",
        "consumer",
        "design.syl:4:5",
        "sequential",
    ] {
        assert!(text.contains(expected), "{expected} in {text}");
    }
    let inactive = report(&request(
        root,
        &[
            "design.syl",
            "--top",
            "Top",
            "--param",
            "ENABLE=false",
            "--param",
            "N=3",
        ],
    ));
    assert_eq!(inactive["hierarchy"].as_array().unwrap().len(), 1);
    assert_eq!(signal(&inactive, "Top.i")["width"], 3);
    assert_eq!(
        inactive["hierarchy"][0]["parameters"],
        json!({"ENABLE":false,"N":"3"})
    );
}

#[test]
fn source_ids_and_widths_agree_with_native_shape_for_streams_and_nested_generates() {
    let root = workspace();
    for (file, top, params, flags) in [
        (
            "examples/mvp/lane_array.syl",
            "LaneArray",
            BTreeMap::from([
                ("W".into(), ParamValue::Nat(17)),
                ("N".into(), ParamValue::Nat(3)),
            ]),
            &["--param", "W=17", "--param", "N=3"][..],
        ),
        (
            "examples/soc/serial_logger.syl",
            "SerialLogger",
            BTreeMap::new(),
            &[][..],
        ),
    ] {
        let mut args = vec![file, "--top", top];
        args.extend(flags);
        let data = report(&request(&root, &args));
        assert_eq!(data["selected"], Value::Null);
        assert_eq!(data["paths"], json!([]));
        let mut host =
            AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(root.clone()));
        let snapshot = host.load(&[root.join(file)]).unwrap();
        let native = SimDesign::from_hwir(snapshot.hwir().unwrap(), top, &params).unwrap();
        let expected = native
            .signals
            .iter()
            .map(|s| (s.source.path.as_str(), s.width))
            .chain(
                native
                    .memories
                    .iter()
                    .map(|s| (s.source.path.as_str(), s.width)),
            )
            .collect::<BTreeMap<_, _>>();
        let actual = data["signals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap(),
                    s["width"].as_u64().unwrap() as u32,
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(expected, actual);
        if top == "LaneArray" {
            assert_eq!(data["hierarchy"].as_array().unwrap().len(), 7);
            let lane = signal(&data, "LaneArray.lanes[2].up.payload");
            assert_eq!(lane["width"], 26);
            assert_eq!(
                lane["drivers"][0]["related_bits"],
                json!({"low":52,"high":77,"dynamic":false})
            );
            assert_eq!(
                signal(&data, "LaneArray.lanes[2].buffered.clk")["clocks"],
                json!(["LaneArray.clk"])
            );
        } else {
            assert_eq!(
                signal(&data, "SerialLogger.tx")["latency"]["reason"],
                "feedback"
            );
            args.extend(["--signal", "tx", "--max-paths", "2", "--max-depth", "1"]);
            let bounded = report(&request(&root, &args));
            assert_eq!(bounded["truncated"], true);
            let paths = bounded["paths"].as_array().unwrap();
            assert_eq!(paths.len(), 2);
            assert_eq!(paths[0]["stop"], "depth_limit");
            assert_eq!(paths[1]["direction"], "downstream");
            for path in paths {
                for key in ["locations", "bits"] {
                    assert_eq!(
                        path[key].as_array().unwrap().len(),
                        path["signals"].as_array().unwrap().len()
                    );
                }
            }
        }
    }
}

#[test]
fn canonical_selection_disambiguates_duplicate_modules_in_a_manifest() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("syl.toml"),
        "[paths]\nworkspace_roots = ['src']\n",
    )
    .unwrap();
    for (name, expr) in [("left", "i"), ("right", "not i")] {
        fs::write(
            root.join(format!("src/{name}.syl")),
            format!("cell Top(i:in Bit)->y:Bit{{y:={expr}}}"),
        )
        .unwrap();
    }
    for args in [&[][..], &["--top", "Top"][..]] {
        let error = failure(root, args);
        assert_eq!(error["code"], "E_INSPECT_TOP");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("left.Top, right.Top")
        );
    }
    fs::write(root.join("steps.json"), r#"[{"drive":{"i":1}}]"#).unwrap();
    let wave = |action: &str, top: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(root)
            .args([
                action,
                "src",
                "--top",
                top,
                "--vcd",
                "wave.vcd",
                "--diagnostics-format=json",
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    let simulate = |top: &str| {
        wave(
            "sim",
            top,
            &["--backend", "cpu-ref", "--stimulus", "steps.json"],
        )
    };
    let ambiguous = simulate("Top");
    assert!(!ambiguous.status.success());
    assert!(ambiguous.stdout.is_empty());
    assert!(!root.join("wave.vcd").exists());
    let errors: Value = serde_json::from_slice(&ambiguous.stderr).unwrap();
    let error = &errors["diagnostics"][0];
    assert_eq!(error["code"], "E_SIM");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("left.Top, right.Top")
    );
    for (side, expected) in [("left", "1"), ("right", "0")] {
        let name = format!("{side}.Top");
        let data = report(&request(root, &["--top", &name, "--signal", "y"]));
        let id = format!("{name}.y");
        assert_eq!(data["selected"], id);
        assert!(
            signal(&data, &id)["source"]["uri"]
                .as_str()
                .unwrap()
                .ends_with(&format!("/{side}.syl"))
        );
        let output = simulate(&name);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let linked = wave("trace", &name, &["--signal", &id, "--changes", "--json"]);
        let trace = report(&linked);
        assert_eq!(trace["vcd"]["provenance"]["status"], "verified");
        let value = &trace["signals"][0];
        assert_eq!(value["path"], id);
        assert_eq!(value["vcd_path"], id);
        assert_eq!(value["source"]["uri"], signal(&data, &id)["source"]["uri"]);
        assert_eq!(value["value"], expected);
    }
}

#[test]
fn invalid_requests_and_failed_compilations_emit_only_structured_diagnostics() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("design.syl"), GENERATED).unwrap();
    assert_eq!(
        failure(root, &["design.syl", "--top", "unknown"])["code"],
        "E_INSPECT_TOP"
    );
    for (args, code) in [
        (&["--signal", "missing"][..], "E_INSPECT_SIGNAL"),
        (&["--max-depth", "0"], "E_INSPECT_LIMIT"),
        (&["--max-depth", "257"], "E_INSPECT_LIMIT"),
        (&["--max-paths", "1025"], "E_INSPECT_LIMIT"),
        (&["--param", "N=1000001"], "E_INSPECT_LIMIT"),
        (&["--param", "N=true"], "E_INSPECT"),
        (&["--param", "N=1", "--param", "N=2"], "E_INSPECT_PARAM"),
    ] {
        let mut request = vec!["design.syl", "--top", "Top"];
        request.extend(args);
        assert_eq!(failure(root, &request)["code"], code, "{request:?}");
    }
    for (source, code) in [
        ("cell Top(", "E_SYNTAX_PARSE"),
        (
            "cell Top()->y:Bit { signal a:Bit a:=not a y:=a }",
            "E_MIDDLE_COMBINATIONAL_CYCLE",
        ),
        (
            "@cdc_sync(src,dst,clk) cell Top(clk:in Clock,src:in Bit)->dst:Bit { dst:=src }",
            "E_MIDDLE_CDC_VIOLATION",
        ),
    ] {
        fs::write(root.join("design.syl"), source).unwrap();
        let error = failure(root, &["design.syl"]);
        assert_eq!(error["code"], code, "{error}");
        assert_eq!(error["location"]["file"], "design.syl");
    }
}

#[test]
fn checked_cdc_channels_and_sampling_edges_share_the_documented_schema() {
    let data = report(&request(
        &workspace(),
        &[
            "examples/std/cdc.syl",
            "--top",
            "PulseSynchronizer",
            "--signal",
            "synced.stage1",
        ],
    ));
    let schema: Value =
        serde_json::from_str(include_str!("../../../api/inspect-v1.schema.json")).unwrap();
    let defs = &schema["$defs"];
    for (value, shape) in [
        (&data, &schema),
        (&data["signals"][0], &defs["signal"]),
        (&data["hierarchy"][0], &defs["instance"]),
        (&data["signals"][0]["drivers"][0], &defs["dependency"]),
        (&data["signals"][0]["source"], &defs["source"]),
        (&data["cdc_edges"][0], &defs["crossing"]),
        (&data["paths"][0], &defs["path"]),
    ] {
        let fields = shape["required"].as_array().unwrap();
        assert_eq!(value.as_object().unwrap().len(), fields.len());
        for field in fields {
            assert!(
                value.get(field.as_str().unwrap()).is_some(),
                "{field} in {value}"
            );
        }
    }
    let crossings = data["cdc_edges"].as_array().unwrap();
    assert!(
        crossings
            .iter()
            .any(|c| c["kind"] == "two_flop_sync" && c["evidence"] == "checked_source")
    );
    assert!(crossings.iter().any(|c| c["kind"] == "sample"
        && c["source_clock"] == "PulseSynchronizer.src_clk"
        && c["destination_clock"] == "PulseSynchronizer.dst_clk"));
}

#[test]
fn opaque_contracts_never_invent_an_internal_path_or_measured_delay() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let source = "@cdc_sync(i, y, clk)
        extern cell Vendor(clk: in Clock, i: in Bit) -> y: Bit
        cell Top(clk: in Clock, i: in Bit) -> y: Bit {
            let v = place Vendor(clk, i)
            y := v
        }";
    fs::write(root.join("design.syl"), source).unwrap();
    let args = ["design.syl", "--signal", "v.y"];
    let data = report(&request(root, &args));
    let output = signal(&data, "Top.v.y");
    assert_eq!(output["latency"], json!({"cycles":null,"reason":"opaque"}));
    assert_eq!(output["clocks"], json!(["Top.clk"]));
    assert_eq!(output["drivers"][0]["kind"], "extern");
    assert_eq!(output["drivers"][0]["signal"], Value::Null);
    assert_eq!(data["cdc_edges"][0]["evidence"], "trusted_extern");
    assert_eq!(data["cdc_edges"][0]["source_clock"], Value::Null);
    assert_eq!(data["paths"][0]["signals"], json!(["Top.v.y"]));
    assert_eq!(data["paths"][0]["stop"], "opaque");
    let text = run(root, &args);
    assert!(text.status.success());
    let human = String::from_utf8(text.stdout).unwrap();
    assert!(human.contains("opaque port"));
    assert!(human.contains("structural latency unknown (opaque)"));
}

#[test]
fn initialization_and_masked_writes_match_the_json_schema() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    // The index reads compiler metadata. Inspecting an initialization site
    // should never open the referenced file or require a simulation backend.
    fs::write(
        root.join("design.syl"),
        r#"cell Top(clk:in Clock, mask:in UInt<2>, data:in UInt<16>) -> y: UInt<16> {
        @mem_init_file("image.hex") mem ram:[2] UInt<16>
        mem_write_masked(ram,clk,1,mask,0,data)
        mem_read_sync(ram,clk,1,0,y)
    }"#,
    )
    .unwrap();
    let data = report(&request(root, &["design.syl", "--signal", "ram"]));
    let drivers = signal(&data, "Top.ram")["drivers"].as_array().unwrap();
    assert!(
        drivers
            .iter()
            .any(|edge| edge["kind"] == "memory_init" && edge["signal"].is_null())
    );
    assert!(drivers.iter().any(|edge| edge["kind"] == "memory_write"
        && edge["role"] == "mask"
        && edge["signal"] == "Top.mask"));
    assert!(!root.join("image.hex").exists());
}

#[test]
fn standalone_inspection_uses_stable_embedded_uris_even_in_paths_and_contracts() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let installed = installed_test::Compiler::new(root);
    fs::write(
        root.join("design.syl"),
        "use std.cdc.TwoStageBitSync
        cell Top<D:Domain>(clk:in Clock<D>,rst:in Reset<D>,i:in Bit)->y:Bit {
            let sync = place TwoStageBitSync<D>(clk,rst,i)
            y:=sync
        }",
    )
    .unwrap();
    let query = |focus, selected| {
        let mut args = vec![
            "inspect",
            "design.syl",
            "--top",
            "Top",
            "--signal",
            selected,
            "--json",
            "--diagnostics-format=json",
        ];
        if focus {
            args.push("--focus");
        }
        installed.run(&args)
    };
    let first = query(false, "sync.stage1");
    let data = report(&first);
    assert_eq!(first.stdout, query(false, "sync.stage1").stdout);
    let selected = query(true, "sync.stage1");
    assert_eq!(selected.stdout, query(true, "sync.stage1").stdout);
    let focus = focus_test::focused(&selected);
    for key in ["hierarchy", "signals", "paths"] {
        assert_eq!(focus[key], data[key], "{key}");
    }
    let channel = focus_test::focused(&query(true, "sync.async_in"));
    assert_eq!(channel["cdc_edges"], data["cdc_edges"]);
    assert_eq!(
        focus["cdc_edges_total"],
        data["cdc_edges"].as_array().unwrap().len()
    );
    let embedded = &data["hierarchy"][1]["definition"]["uri"];
    let uri = embedded.as_str().unwrap();
    assert!(
        uri.starts_with("syl-std:///") && uri.ends_with("/cdc.syl"),
        "{uri}"
    );
    assert!(
        data["hierarchy"][1]["source"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/design.syl")
    );
    let stage = signal(&data, "Top.sync.stage1");
    for site in [
        &stage["source"],
        &stage["drivers"][0]["source"],
        &stage["consumers"][0]["source"],
        &data["cdc_edges"][0]["source"],
        &data["paths"][0]["locations"][0],
    ] {
        assert_eq!(&site["uri"], embedded);
    }
}

#[test]
fn generated_result_source_paths_survive_legal_rtl_names_and_collisions() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for op in ["place", "inplace"] {
        for (count, source_slot) in [("N", "slots[j_0]"), ("2", "slots[1]")] {
            let source = format!(
                "cell Item(clk:in Clock, i:in Bit) -> y:Bit {{
                reg q:Bit
                next q := i
                y := q
            }}
            cell Top<N:nat=2,>(clk:in Clock, spare:in Bit, i:in [{count}] Bit) -> y:Bit {{
                signal slots_j_0_: Bit := spare
                let slots = for j in 0..{count} {{
                    signal sampled:Bit := i[j]
                    {op} Item(clk,sampled)
                }}
                y := slots_j_0_
            }}"
            );
            fs::write(root.join("design.syl"), source).unwrap();
            let data = report(&request(root, &["design.syl", "--top", "Top"]));
            let binding = signal(&data, "Top.slots[1]");
            assert_eq!(signal(&data, "Top.slots[1].q")["latency"]["cycles"], 1);
            let physical = binding["physical_name"].as_str().unwrap();
            assert_ne!(physical, "slots_j_0_");
            assert!(
                physical
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            );
            let emitted = Command::new(env!("CARGO_BIN_EXE_sylc"))
                .current_dir(root)
                .args([
                    "emit",
                    "design.syl",
                    "--top",
                    "Top",
                    "--source-map",
                    "design.map.json",
                    "--out",
                    "design.sv",
                ])
                .output()
                .unwrap();
            assert!(
                emitted.status.success(),
                "{}",
                String::from_utf8_lossy(&emitted.stderr)
            );
            let sv = fs::read_to_string(root.join("design.sv")).unwrap();
            let map: Value =
                serde_json::from_slice(&fs::read(root.join("design.map.json")).unwrap()).unwrap();
            let module = map["modules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|module| module["name"] == "Top")
                .unwrap();
            let symbol = module["symbols"]
                .as_array()
                .unwrap()
                .iter()
                .find(|symbol| symbol["name"] == physical)
                .unwrap();
            assert_eq!(symbol["source_name"], source_slot);
            assert_eq!(symbol["source"]["range"], binding["source"]["range"]);
            let offset = |name: &str| symbol["generated"][name].as_u64().unwrap() as usize;
            assert_eq!(&sv[offset("start_byte")..offset("end_byte")], physical);
        }
    }
}

#[test]
fn memory_word_arguments_check_depth_and_packed_bits_separately() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join("ram.syl");
    let args = ["ram.syl", "--top", "Top"];
    let sample = r#"
cell Sample(clk:in Clock, i:in Bit) -> y:Bit { reg q:Bit next q:=i y:=q }
cell Top(clk:in Clock, data:in UInt<4>, addr:in UInt<3>, sel:in UInt<2>) -> y:Bit {
    mem ram:[8]UInt<4>
    mem_write(ram,clk,1,addr,data)
    let v = place Sample(clk, ram[addr][sel])
    y := v
}"#;
    for (mode, id) in [("place", "Top.v.i"), ("inplace", "Top.v.q")] {
        let source = sample.replace("= place", &format!("= {mode}"));
        fs::write(&path, &source).unwrap();
        let data = report(&request(root, &args));
        let drivers = signal(&data, id)["drivers"].as_array().unwrap();
        for (role, name) in [
            ("data", "Top.ram"),
            ("address", "Top.addr"),
            ("address", "Top.sel"),
        ] {
            assert!(
                drivers
                    .iter()
                    .any(|d| d["role"] == role && d["signal"] == name),
                "{mode} {drivers:?}"
            );
        }
        for (operand, code) in [
            ("ram[8][sel]", "E_MIDDLE_TYPE_MISMATCH"),
            ("ram[addr][4]", "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"),
            ("data[4]", "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"),
        ] {
            fs::write(&path, source.replace("ram[addr][sel]", operand)).unwrap();
            let error = failure(root, &args);
            assert_eq!(error["code"], code, "{mode} {operand} {error}");
        }
    }
}
