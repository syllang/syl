use super::*;
use clap::builder::PossibleValue;

#[test]
fn ranged_numeric_options_retain_type_and_extended_help() {
    let mut app = Command::new("app")
        .arg(
            Arg::new("depth")
                .long("depth")
                .value_parser(clap::value_parser!(u32).range(1..))
                .help("Depth")
                .long_help("Depth in rising edges, including reset"),
        )
        .arg(
            Arg::new("context")
                .long("context")
                .value_parser(clap::value_parser!(u16).range(0..=64)),
        );
    app.build();
    let args = arguments(&app, |arg| arg.get_action().takes_values());
    assert_eq!(args.len(), 2);
    assert_eq!(args[0]["help"], "Depth in rising edges, including reset");
    assert!(
        args.iter()
            .all(|arg| arg["value_type"] == "unsigned_integer")
    );
}

#[test]
fn output_selectors_reference_real_options() {
    fn visit(command: &Value, inherited: &BTreeSet<String>) {
        let names = |key| {
            command[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|arg| arg["name"].as_str().unwrap().to_owned())
        };
        let mut globals = inherited.clone();
        globals.extend(names("global_arguments"));
        let available: BTreeSet<_> = names("arguments").chain(globals.iter().cloned()).collect();
        if command.get("outputs").is_some() {
            let outputs = command["outputs"]
                .as_array()
                .unwrap_or_else(|| panic!("missing output contract for {}", command["name"]));
            assert_eq!(
                available.contains("--json"),
                outputs
                    .iter()
                    .any(|o| o["stream"] == "stdout" && o["format"] == "json"),
                "{}",
                command["name"]
            );
        }
        for output in command["outputs"].as_array().into_iter().flatten() {
            let selectors = ["when_present", "when_absent"]
                .into_iter()
                .flat_map(|key| output[key].as_array().into_iter().flatten())
                .chain(output.get("path_arg"));
            for selector in selectors {
                assert!(
                    available.contains(selector.as_str().unwrap()),
                    "{} {output}",
                    command["name"]
                );
            }
            if let Some(conditions) = output["when_values"].as_object() {
                for (key, values) in conditions {
                    let arg = command["arguments"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|a| a["name"] == *key)
                        .unwrap();
                    for value in values.as_array().unwrap() {
                        assert!(arg["values"].as_array().unwrap().contains(value));
                    }
                }
            }
            if output["format"] == "json" {
                assert!(output.get("schema_version").is_some());
                assert!(output["fields"].is_array() || output["type"] == "array");
            }
        }
        for child in command["commands"].as_array().unwrap() {
            visit(child, &globals);
        }
    }

    let inventory = serde_json::from_str(&render(&Options { json: true })).unwrap();
    visit(&inventory, &BTreeSet::new());
}

#[test]
fn declared_requirements_are_enforced_by_the_parser() {
    let data: Value = serde_json::from_str(&render(&Options { json: true })).unwrap();
    for cmd in data["commands"].as_array().unwrap() {
        let Some(requires) = cmd["requires"].as_object() else {
            continue;
        };
        for flag in requires.keys() {
            let mut args = vec!["sylc", cmd["name"].as_str().unwrap()];
            if cmd["name"] == "csr" {
                args.push("map.toml");
            }
            if cmd["name"] == "trace" {
                args.extend(["--vcd", "x.vcd"]);
            }
            let mut next = Some(flag.as_str());
            while let Some(name) = next {
                let arg = cmd["arguments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["name"] == name)
                    .unwrap();
                args.push(name);
                if arg["min_values"] != 0 {
                    args.push(arg["values"][0].as_str().unwrap_or("1"));
                }
                next = requires.get(name).map(|v| v.as_str().unwrap());
                let parsed = SylcApp::try_parse_from(args.iter().copied());
                if next.is_some() {
                    assert_eq!(
                        parsed.unwrap_err().error.kind(),
                        clap::error::ErrorKind::MissingRequiredArgument,
                        "{args:?}"
                    );
                } else {
                    parsed.unwrap_or_else(|e| panic!("{args:?} {}", e.error));
                }
            }
        }
    }
}

#[test]
fn nested_commands_keep_declared_globals_and_omit_hidden_entries() {
    let mut app = Command::new("app")
        .arg(Arg::new("root").long("root").global(true))
        .subcommand(Command::new("private").hide(true))
        .subcommand(
            Command::new("group")
                .visible_alias("other")
                .arg(Arg::new("local").long("local").global(true))
                .subcommand_required(true)
                .subcommand(
                    Command::new("leaf")
                        .arg(Arg::new("secret").long("secret").hide(true))
                        .arg(
                            Arg::new("mode")
                                .long("mode")
                                .visible_alias("mapping")
                                .require_equals(true)
                                .default_value("visible")
                                .hide_default_value(true)
                                .value_parser([
                                    PossibleValue::new("visible"),
                                    PossibleValue::new("private").hide(true),
                                ]),
                        ),
                ),
        );
    app.build();
    let tree = commands(&app, &[]);
    assert_eq!(tree.len(), 1);
    let group = &tree[0];
    assert_eq!(group["name"], "group");
    assert_eq!(group["aliases"], json!(["other"]));
    assert_eq!(group["subcommand_required"], true);
    let globals = group["global_arguments"].as_array().unwrap();
    assert_eq!(globals.len(), 1);
    assert_eq!(globals[0]["name"], "--local");

    let leaf = &group["commands"][0];
    assert_eq!(leaf["name"], "leaf");
    assert!(leaf.get("global_arguments").is_none());
    assert!(leaf["outputs"].is_null());
    let flags = leaf["arguments"].as_array().unwrap();
    assert_eq!(flags.len(), 2); // mode and generated help
    assert_eq!(flags[0]["name"], "--mode");
    assert_eq!(flags[0]["aliases"], json!(["--mapping"]));
    assert_eq!(flags[0]["require_equals"], true);
    assert_eq!(flags[0]["values"], json!(["visible"]));
    assert!(flags[0].get("defaults").is_none());
}
