use super::*;

const WIDTH: &str = "cell Top<N:nat, W:nat=N+1>(x:in UInt<W>, y:out UInt<W>) { y:=x }\n";
const JSON: &str = "--diagnostics-format=json";

#[test]
fn concrete_and_template_checks_do_not_change_unselected_behavior() {
    let p = TestProject::new();
    p.write("top.syl", WIDTH);
    success(&p.run("", &["check", "top.syl"]));
    let generic = p.run("", &["instance", "--template", "--top", "Top", "top.syl"]);
    success(&generic);
    let template: Value = serde_json::from_slice(&generic.stdout).unwrap();
    assert_eq!(template["mode"], "template");
    assert_eq!(template["parameters"], json!({}));
    assert_eq!(template["port_widths"], json!({}));

    for cmd in ["check", "instance"] {
        let result = p.run("", &[cmd, "top.syl", "--top", "Top", JSON]);
        failure(&result);
        assert!(
            report(&result)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("missing parameter")
        );
        success(&p.run("", &[cmd, "top.syl", "--top", "Top", "--param", "N=7"]));
    }
    let file = "selection.json";
    success(&p.run(
        "",
        &[
            "instance", "--top", "Top", "--param", "N=7", "--out", file, "top.syl",
        ],
    ));
    let record: Value = serde_json::from_slice(&fs::read(p.0.join(file)).unwrap()).unwrap();
    assert_eq!(record["parameters"], json!({"N": "7","W": "8"}));
    assert_eq!(record["defaulted"], json!(["W"]));
    assert_eq!(record["port_widths"], json!({"x":8, "y":8}));
    let check = p.run("", &["check", "top.syl", "--instance", file, JSON]);
    success(&check);
    assert!(check.stdout.is_empty());
    assert_eq!(report(&check)["diagnostics"], json!([]));
    p.write("top.syl", &format!("// edited\n{WIDTH}"));
    let stale = p.run("", &["--instance", file, "check", "top.syl", JSON]);
    failure(&stale);
    assert!(
        report(&stale)["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("top.syl")
    );
}

#[test]
fn concrete_instance_checks_the_selected_top_and_reachable_placements() {
    let p = TestProject::new();
    p.write(
        "bus.syl",
        "cell Leaf<K: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) { q[7] := d }
cell Top<N: nat = 2, M: nat = N + 1>(q: inout [pow2(M)] Bit, d: in Bit) {
    place Leaf<M>(q: q, d: d)
}",
    );
    success(&p.run("", &["check", "bus.syl"]));
    success(&p.run("", &["instance", "--template", "--top", "Top", "bus.syl"]));
    let previous = p.write("previous.json", "keep");
    for (top, parameter) in [("Leaf", "K=2"), ("Top", "N=1")] {
        let original = p.run("", &["instance", "bus.syl", "--top", top]);
        success(&original);
        let mut modified: Value = serde_json::from_slice(&original.stdout).unwrap();
        assert_eq!(modified["port_widths"]["q"], 8);
        modified["port_widths"]["q"] = json!(4);
        if top == "Top" {
            modified["parameters"] = json!({"N":"1", "M":"2"});
            modified["defaulted"] = json!(["M"]);
        } else {
            modified["parameters"] = json!({"K":"2"});
            modified["defaulted"] = json!([]);
        }
        p.write("invalid.json", &modified.to_string());
        let args = ["bus.syl", "--top", top, "--param", parameter, JSON];
        let checked = p.run("", &[&["check"][..], &args].concat());
        let exported = p.run(
            "",
            &[&["instance", "--out", "previous.json"][..], &args].concat(),
        );
        let imported = p.run(
            "",
            &["check", "bus.syl", "--instance", "invalid.json", JSON],
        );
        for result in [&checked, &exported, &imported] {
            failure(result);
            assert_eq!(report(result), report(&checked));
        }
        let diagnostic = &report(&checked)["diagnostics"][0];
        assert_eq!(diagnostic["code"], "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
        assert!(diagnostic["message"].as_str().unwrap().contains("4 bits"));
        assert_eq!(diagnostic["location"]["file"], "bus.syl");
        if top == "Top" {
            assert_eq!(diagnostic["related"][0]["location"]["file"], "bus.syl");
        }
        assert_eq!(fs::read_to_string(&previous).unwrap(), "keep");
    }
}

#[test]
fn standalone_handoff_changes_only_the_directory_prefix() {
    let p = TestProject::new();
    p.write("examples/link.syl", CLEAN);
    let selected = p.run("", &["instance", "examples/link.syl", "--top", "Top"]);
    success(&selected);
    let record = String::from_utf8(selected.stdout).unwrap();
    assert!(record.contains("examples.link.Top"));
    p.write("new location/link.syl", CLEAN);
    p.write("new location/link.json", &record);
    let args = ["check", "--instance", "link.json", "link.syl", JSON];
    success(&p.run("new location", &args));
    p.write("new location/link.syl", &format!("// edited\n{CLEAN}"));
    failure(&p.run("new location", &args));
}

#[test]
fn manifest_relative_pins_survive_relocation_and_distinguish_same_named_files() {
    let p = TestProject::new();
    for dir in ["source", "relocated project"] {
        p.write(
            &format!("{dir}/syl.toml"),
            "[paths]\nworkspace_roots=['src']\n",
        );
        p.write(&format!("{dir}/src/a/bus.syl"), CLEAN);
        p.write(
            &format!("{dir}/src/b/bus.syl"),
            "cell Other(q:out Bit) { q:=0 }\n",
        );
    }
    let args = ["instance", "--top", "a.bus.Top"];
    let first = p.run("source", &args);
    success(&first);
    let second = p.run(
        "",
        &[&args[..], &["--manifest", "relocated project/syl.toml"]].concat(),
    );
    success(&second);
    assert_eq!(first.stdout, second.stdout);
    let text = String::from_utf8(first.stdout).unwrap();
    assert!(text.contains("src/a/bus.syl"));
    assert!(text.contains("src/b/bus.syl"));
    assert!(!text.contains(&p.0.display().to_string()));
    p.write("export/selection.json", &text);
    let verify = ["check", "--instance", "../export/selection.json", JSON];
    success(&p.run("relocated project", &verify));
    p.write(
        "relocated project/src/b/bus.syl",
        "cell Other(q:out Bit) { q:=1 }\n",
    );
    let stale = p.run("relocated project", &verify);
    failure(&stale);
    assert!(
        report(&stale)["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("src/b/bus.syl")
    );
}

#[test]
fn export_refuses_all_input_aliases_and_preserves_previous_output_on_failure() {
    let p = TestProject::new();
    let source = p.write("src/top.syl", CLEAN);
    let manifest = p.write("syl.toml", "[paths]\nworkspace_roots=['src']\n");
    fs::hard_link(&source, p.0.join("alias.json")).unwrap();
    for path in ["src/top.syl", "alias.json", "syl.toml"] {
        let out = p.run("", &["instance", "--top", "Top", "--out", path, JSON]);
        failure(&out);
        assert!(
            report(&out)["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("overwrite input")
        );
    }
    assert_eq!(fs::read_to_string(&source).unwrap(), CLEAN);
    assert_eq!(
        fs::read_to_string(manifest).unwrap(),
        "[paths]\nworkspace_roots=['src']\n"
    );
    p.write("src/top.syl", DUPLICATE);
    let existing = p.write("previous.json", "keep");
    let rejected = p.run(
        "",
        &["instance", "--top", "Top", "--out", "previous.json", JSON],
    );
    failure(&rejected);
    assert_eq!(
        report(&rejected)["diagnostics"][0]["location"]["file"],
        "src/top.syl"
    );
    assert_eq!(fs::read_to_string(existing).unwrap(), "keep");
}

#[test]
fn imported_records_never_supply_a_project_path_or_override_cli_options() {
    let p = TestProject::new();
    p.write("top.syl", CLEAN);
    let exported = p.run("", &["instance", "--top", "Top", "top.syl"]);
    success(&exported);
    let original = String::from_utf8(exported.stdout).unwrap();
    for record in [
        original.replace("\"schema_version\": 1", "\"schema_version\": 8"),
        original.replace(
            "\"module\": \"Top\"",
            "\"module\": \"Top\", \"module\": \"Top\"",
        ),
        original.replace("\"path\": \"top.syl\"", "\"path\": \"../elsewhere.syl\""),
    ] {
        assert_ne!(record, original);
        p.write("invalid.json", &record);
        let out = p.run(
            "",
            &["check", "--instance", "invalid.json", "top.syl", JSON],
        );
        failure(&out);
        assert_eq!(report(&out)["diagnostics"][0]["code"], "E_CLI");
    }
    p.write("valid.json", &original);
    failure(&p.run("", &["check", "--instance", "valid.json", JSON]));
    failure(&p.run("", &["fmt", "--instance", "valid.json", "top.syl", JSON]));
    assert_eq!(fs::read_to_string(p.0.join("top.syl")).unwrap(), CLEAN);
}
