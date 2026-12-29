use super::*;

fn parse(args: &[&str]) -> Result<CliInvocation, String> {
    SylcApp::try_parse_from(args)
        .map_err(|e| e.error.to_string())?
        .into_invocation()
}

#[test]
fn legacy_and_subcommand_invocations_share_global_options() {
    for args in [
        vec!["sylc", "a.syl"],
        vec!["sylc", "--out", "o.sv", "--std-root", "s", "a.syl"],
        vec!["sylc", "check", "a.syl"],
        vec!["sylc", "check", "--manifest", "m.toml"],
        vec!["sylc", "--manifest", "m.toml", "check"],
        vec![
            "sylc",
            "emit",
            "--out",
            "o.sv",
            "--package-root",
            "p",
            "a.syl",
        ],
        vec!["sylc", "--diagnostics-format", "json", "check", "a.syl"],
        vec!["sylc", "--out", "o.sv", "emit", "a.syl"],
    ] {
        assert!(parse(&args).is_ok(), "{args:?}: {:?}", parse(&args));
    }
    let legacy = parse(&["sylc", "--out", "o.sv", "--std-root", "s", "a.syl"]).unwrap();
    assert_eq!(
        legacy.mode,
        RunMode::Emit(OutputArgs {
            out_path: Some("o.sv".into()),
            ..Default::default()
        })
    );
    assert_eq!(legacy.inputs, [PathBuf::from("a.syl")]);
    assert_eq!(legacy.common.std_roots, [PathBuf::from("s")]);
    let check = parse(&[
        "sylc",
        "--std-root",
        "first",
        "check",
        "--std-root",
        "second",
        "--package-root",
        "p",
        "--manifest",
        "m.toml",
        "--diagnostics-format",
        "json",
    ])
    .unwrap();
    assert_eq!(check.mode, RunMode::Check(Default::default()));
    assert_eq!(
        check.common.std_roots,
        [PathBuf::from("first"), PathBuf::from("second")]
    );
    assert_eq!(check.common.package_roots, [PathBuf::from("p")]);
    assert_eq!(check.common.manifest, Some("m.toml".into()));
    assert_eq!(check.common.diagnostics_format, DiagnosticsFormat::Json);
}

#[test]
fn deferred_commands_enforce_required_arguments_across_global_options() {
    let args = [
        "sylc",
        "--manifest",
        "check",
        "--std-root",
        "before",
        "sim",
        "--std-root",
        "after",
        "--diagnostics-format=json",
        "counter.syl",
    ];
    let missing = SylcApp::try_parse_from(args).unwrap_err().error;
    assert_eq!(
        missing.kind(),
        clap::error::ErrorKind::MissingRequiredArgument
    );
    assert!(missing.to_string().contains("--top <TOP>"));

    let invocation = parse(&[&args[..], &["--top", "emit"]].concat()).unwrap();
    assert_eq!(invocation.common.manifest, Some("check".into()));
    assert_eq!(
        invocation.common.std_roots,
        [PathBuf::from("before"), PathBuf::from("after")]
    );
    assert_eq!(
        invocation.common.diagnostics_format,
        DiagnosticsFormat::Json
    );
    assert_eq!(invocation.inputs, [PathBuf::from("counter.syl")]);
    assert!(matches!(invocation.mode, RunMode::Sim(args) if args.top.as_deref() == Some("emit")));
}

#[test]
fn invalid_output_and_positional_combinations_are_rejected() {
    for args in [
        vec!["sylc", "check", "--out", "o.sv"],
        vec!["sylc", "--out", "o.sv", "check"],
        vec!["sylc", "--out", "a.sv", "emit", "--out", "b.sv"],
        vec!["sylc", "a.syl", "check"],
        vec!["sylc", "a.syl", "emit"],
        vec!["sylc", "check", "--diagnostics-format", "yaml"],
    ] {
        assert!(parse(&args).is_err(), "accepted {args:?}");
    }
}

#[test]
fn shared_options_appear_in_every_help_screen() {
    for args in [
        vec!["sylc", "--help"],
        vec!["sylc", "check", "--help"],
        vec!["sylc", "emit", "--help"],
    ] {
        let help = SylcApp::try_parse_from(args).unwrap_err().error;
        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
        let help = help.to_string();
        for flag in [
            "--manifest",
            "--std-root",
            "--package-root",
            "--diagnostics-format",
            "--machine",
        ] {
            assert!(help.contains(flag));
        }
    }
}

#[test]
fn machine_flag_cannot_be_consumed_as_a_bare_argument_value() {
    use clap::CommandFactory;
    fn visit(command: &clap::Command) {
        for arg in command.get_arguments() {
            // The error path identifies the bare global option even when
            // Clap cannot return any matches. Keep this distinction unambiguous.
            assert!(!arg.is_allow_hyphen_values_set(), "{command} {arg}");
            assert!(!arg.is_trailing_var_arg_set(), "{command} {arg}");
        }
        for child in command.get_subcommands() {
            visit(child);
        }
    }
    let mut command = SylcApp::command();
    command.build();
    visit(&command);
    assert!(
        !SylcApp::try_parse_from(["--machine", "--bogus"])
            .unwrap_err()
            .machine
    );
}

#[test]
fn repeated_root_recovery_respects_equals_values_and_end_of_options() {
    let named_roots = parse(&[
        "sylc",
        "--std-root",
        "check",
        "check",
        "--package-root",
        "emit",
    ])
    .unwrap();
    assert_eq!(named_roots.common.std_roots, [PathBuf::from("check")]);
    assert_eq!(named_roots.common.package_roots, [PathBuf::from("emit")]);
    let invocation = parse(&[
        "sylc",
        "--std-root=first",
        "--package-root=p",
        "check",
        "--std-root=second",
        "--package-root",
        "q",
        "--",
        "--std-root=filename",
    ])
    .unwrap();
    assert_eq!(
        invocation.common.std_roots,
        [PathBuf::from("first"), PathBuf::from("second")]
    );
    assert_eq!(
        invocation.common.package_roots,
        [PathBuf::from("p"), PathBuf::from("q")]
    );
    assert_eq!(invocation.inputs, [PathBuf::from("--std-root=filename")]);
    let invocation = parse(&[
        "sylc",
        "--manifest",
        "check",
        "--out",
        "emit",
        "--std-root",
        "root",
        "a.syl",
    ])
    .unwrap();
    assert_eq!(invocation.common.manifest, Some("check".into()));
    assert_eq!(
        invocation.mode,
        RunMode::Emit(OutputArgs {
            out_path: Some("emit".into()),
            ..Default::default()
        })
    );
}

#[cfg(unix)]
#[test]
fn repeated_roots_preserve_non_utf8_paths() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let path = OsString::from_vec(b"--std-root=\xff".to_vec());
    let app = SylcApp::try_parse_from([
        OsString::from("sylc"),
        path,
        OsString::from("check"),
        OsString::from("--std-root=second"),
    ])
    .unwrap();
    assert_eq!(
        app.common.std_roots,
        [
            PathBuf::from(OsString::from_vec(vec![0xff])),
            PathBuf::from("second")
        ]
    );
}

#[test]
fn multi_file_options_require_emission_and_consistent_destinations() {
    for flag in [
        vec!["--out-dir", "dir"],
        vec!["--filelist", "list"],
        vec!["--source-comments"],
        vec!["--source-map", "map.json"],
    ] {
        for before in [true, false] {
            let mut args = vec!["sylc"];
            if !before {
                args.push("check");
            }
            args.extend_from_slice(&flag);
            if before {
                args.push("check");
            }
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
    for args in [
        vec!["sylc", "--out", "one", "emit", "--out-dir", "many"],
        vec!["sylc", "emit", "--out", "one", "--out-dir", "many"],
        vec!["sylc", "--filelist", "list"],
        vec![
            "sylc",
            "--source-map",
            "a.json",
            "emit",
            "--source-map",
            "b.json",
        ],
    ] {
        assert!(parse(&args).is_err(), "{args:?}");
    }
}

#[test]
fn command_names_can_be_values_on_both_sides_of_emit() {
    let invocation = parse(&[
        "sylc",
        "--manifest",
        "init",
        "--out-dir",
        "check",
        "--std-root",
        "new",
        "--package-root",
        "test",
        "emit",
        "--filelist",
        "fmt",
        "--std-root=sim",
        "--package-root",
        "emit",
        "--source-comments",
        "--",
        "check",
        "--std-root=literal",
    ])
    .unwrap();
    assert_eq!(invocation.common.manifest, Some("init".into()));
    assert_eq!(
        invocation.common.std_roots,
        [PathBuf::from("new"), PathBuf::from("sim")]
    );
    assert_eq!(
        invocation.common.package_roots,
        [PathBuf::from("test"), PathBuf::from("emit")]
    );
    assert_eq!(
        invocation.inputs,
        [PathBuf::from("check"), PathBuf::from("--std-root=literal")]
    );
    assert_eq!(
        invocation.mode,
        RunMode::Emit(OutputArgs {
            out_dir: Some("check".into()),
            filelist: Some("fmt".into()),
            source_comments: true,
            ..Default::default()
        })
    );
}

#[test]
fn workflow_subcommands_cannot_discard_legacy_inputs_or_outputs() {
    for command in [
        &["init"][..],
        &["new", "demo"],
        &["fmt"],
        &["test"],
        &["sim", "top.syl", "--top", "Top"],
    ] {
        for legacy in [
            &["input.syl"][..],
            &["--out", "out.sv"],
            &["--source-comments"],
        ] {
            let mut args = vec!["sylc"];
            args.extend_from_slice(legacy);
            args.extend_from_slice(command);
            let message = parse(&args).unwrap_err();
            assert!(
                message.starts_with("unexpected emit arguments before "),
                "{args:?}: {message}"
            );
        }
    }
}

#[test]
fn option_values_cannot_swallow_a_flag_or_an_end_of_options_marker() {
    for args in [
        vec!["sylc", "--out", "--no-std", "top.syl"],
        vec!["sylc", "emit", "--out-dir", "--", "top.syl"],
        vec!["sylc", "--manifest", "--std-root=src", "check"],
        vec!["sylc", "--std-root", "--", "top.syl"],
    ] {
        assert!(SylcApp::try_parse_from(&args).is_err(), "{args:?}");
    }
    let invocation = parse(&["sylc", "--out", "-", "top.syl"]).unwrap();
    assert_eq!(
        invocation.mode,
        RunMode::Emit(OutputArgs {
            out_path: Some("-".into()),
            ..Default::default()
        })
    );
}

#[test]
fn top_selection_is_explicit_and_confined_to_its_command() {
    for mode in ["emit", "check", "sim", "test"] {
        let invocation = parse(&["sylc", "--top", mode, "emit", "file.syl"]).unwrap();
        assert!(
            matches!(invocation.mode, RunMode::Emit(args) if args.top.as_deref() == Some(mode))
        );
    }
    for args in [
        vec!["sylc", "--top", "A", "emit", "--top", "B", "file.syl"],
        vec!["sylc", "--top", "A", "check", "file.syl"],
        vec!["sylc", "fmt", "--top", "A", "file.syl"],
        vec!["sylc", "check", "--param", "K=1", "file.syl"],
        vec![
            "sylc",
            "--instance",
            "a.json",
            "check",
            "--instance",
            "b.json",
        ],
        vec![
            "sylc",
            "check",
            "--instance",
            "a.json",
            "--top",
            "A",
            "file.syl",
        ],
        vec![
            "sylc",
            "--instance",
            "a.json",
            "check",
            "--top",
            "A",
            "file.syl",
        ],
        vec![
            "sylc",
            "check",
            "--param",
            "K=1",
            "--instance",
            "a.json",
            "file.syl",
        ],
        vec!["sylc", "check", "--top", "A", "--top", "B", "file.syl"],
        vec![
            "sylc",
            "instance",
            "--top",
            "A",
            "--param",
            "K=1",
            "--template",
        ],
        vec!["sylc", "test", "--instance", "a.json", "file.syl"],
        vec!["sylc", "--top", "A", "sim", "file.syl", "--top", "B"],
    ] {
        assert!(parse(&args).is_err(), "accepted {args:?}");
    }
    for args in [
        vec!["sylc", "check", "--top", "A", "file.syl"],
        vec!["sylc", "check", "--top", "A", "--param", "K=1", "file.syl"],
        vec!["sylc", "check", "--instance", "a.json", "file.syl"],
        vec!["sylc", "--instance", "a.json", "check", "file.syl"],
    ] {
        assert!(parse(&args).is_ok(), "rejected {args:?}");
    }
}
