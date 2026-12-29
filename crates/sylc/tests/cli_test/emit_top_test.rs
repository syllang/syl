use super::*;

#[test]
fn scoped_emit_preserves_expansion_edges_and_disambiguates_canonical_names() {
    let project = TestProject::new();
    project.write(
        "a.syl",
        "cell Fifo(x: out Bit) { x := 1 }\ncell Left(x: out Bit) { let f = place Fifo(x: x) }\n",
    );
    project.write(
        "b.syl",
        "cell Fifo(z: out Bit) { z := 0 }\ncell Right(z: out Bit) { let f = place Fifo(z: z) }\n",
    );
    project.write("main.syl", "use a.Left\nuse b.Right\ncell Top(x: out Bit, z: out Bit) {\nlet one = inplace Left(x: x)\nlet two = inplace Right(z: z)\n}\n");
    let read = |name: &str| fs::read_to_string(project.0.join(name)).unwrap();
    success(&project.run(
        ".",
        &[
            "emit",
            "main.syl",
            "--top",
            "main.Top",
            "--out-dir",
            "sv",
            "--source-comments",
        ],
    ));
    assert_eq!(read("sv/filelist.f"), "a__Fifo.sv\nb__Fifo.sv\nTop.sv\n");
    assert_eq!(fs::read_dir(project.0.join("sv")).unwrap().count(), 4);
    let top = read("sv/Top.sv");
    assert!(top.contains("a__Fifo one_f_inst (.x(x));"));
    assert!(top.contains("a.syl:2 (via Left:one)"));
    assert!(top.contains("b__Fifo two_f_inst (.z(z));"));
    assert!(read("sv/a__Fifo.sv").contains("// syl: a.Fifo"));
    lint_filelist(&project.0.join("sv"), "filelist.f");

    let standalone = project.run(".", &["emit", "--top", "Top", "main.syl"]);
    success(&standalone);
    success(&project.run(
        ".",
        &[
            "--top", "Top", "emit", "--out", "one.sv", "b.syl", "a.syl", "main.syl",
        ],
    ));
    assert_eq!(read("one.sv").as_bytes(), standalone.stdout);
    assert!(!read("one.sv").contains("// source:"));
    let names = |text: &str| {
        text.lines()
            .filter_map(|line| line.strip_prefix("module "))
            .map(|line| line.split_whitespace().next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&read("one.sv")), ["a__Fifo", "b__Fifo", "Top"]);
    for selector in ["a.Fifo", "a__Fifo"] {
        let selected = project.run(".", &["--top", selector, "main.syl"]);
        success(&selected);
        assert_eq!(
            names(&String::from_utf8(selected.stdout).unwrap()),
            ["a__Fifo"]
        );
    }
    let all = project.run(".", &["emit", "main.syl"]);
    success(&all);
    assert_eq!(names(&String::from_utf8(all.stdout).unwrap()).len(), 5);

    for (name, reason) in [("Fifo", "a.Fifo, b.Fifo"), ("fifo", "unknown top module")] {
        let failed = project.run(
            ".",
            &[
                "emit",
                "--top",
                name,
                "main.syl",
                "--out-dir",
                "absent",
                "--diagnostics-format",
                "json",
            ],
        );
        failure(&failed);
        let errors = report(&failed);
        assert_eq!(errors["diagnostics"][0]["code"], "E_EMIT_TOP");
        assert!(
            errors["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains(reason)
        );
        assert!(!project.0.join("absent").exists());
    }
}

#[test]
fn selected_emit_links_external_implementations_and_protects_inputs() {
    let project = TestProject::new();
    let text = "extern cell Vendor(x: in Bit) -> y: Bit\ncell Top(x: in Bit) -> y: Bit { let result = place Vendor(x: x) y := result }\n";
    let input = project.write("top.syl", text);
    project.write(
        "Vendor.sv",
        "module Vendor(input x, output y); assign y = ~x; endmodule\n",
    );
    let error = project.run(".", &["emit", "--top", "Vendor", "top.syl"]);
    failure(&error);
    assert!(String::from_utf8_lossy(&error.stderr).contains("extern cell"));
    fs::hard_link(&input, project.0.join("alias.sv")).unwrap();
    for args in [
        vec!["emit", "--top", "Top", "top.syl", "--out", "alias.sv"],
        vec![
            "emit",
            "--top",
            "Top",
            "top.syl",
            "--out-dir",
            "sv",
            "--filelist",
            "alias.sv",
        ],
    ] {
        let failed = project.run(".", &args);
        failure(&failed);
        assert!(String::from_utf8_lossy(&failed.stderr).contains("overwrite input"));
        assert!(!project.0.join("sv/Top.sv").exists());
    }
    assert_eq!(fs::read_to_string(input).unwrap(), text);
    success(&project.run(
        ".",
        &[
            "emit",
            "--top",
            "Top",
            "top.syl",
            "--out-dir",
            "external sv",
            "--filelist",
            "rtl.f",
        ],
    ));
    let filelist = fs::read_to_string(project.0.join("rtl.f")).unwrap();
    assert_eq!(filelist.lines().count(), 1);
    assert!(filelist.contains("Top.sv"));
    assert!(!project.0.join("external sv/Vendor.sv").exists());
    project.write("linked.f", &format!("Vendor.sv\n{filelist}"));
    lint_filelist(&project.0, "linked.f");
}

#[test]
fn serial_logger_filelist_is_standalone_and_dependency_only() {
    let project = TestProject::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&project.0)
        .args([
            "emit",
            "--top",
            "SerialLogger",
            "--out-dir",
            "sv",
            "--std-root",
        ])
        .arg(root.join("std"))
        .arg(root.join("soc/serial_logger.syl"))
        .output()
        .unwrap();
    success(&output);
    let dir = project.0.join("sv");
    let filelist = fs::read_to_string(dir.join("filelist.f")).unwrap();
    let files = filelist.lines().collect::<Vec<_>>();
    assert_eq!(files.len(), fs::read_dir(&dir).unwrap().count() - 1);
    for unused in [
        "SinglePortRam.sv",
        "StreamPriorityArbiter.sv",
        "AsyncFifo.sv",
        "SimpleBusDecoder.sv",
    ] {
        assert!(!files.contains(&unused), "unexpected {unused}: {filelist}");
    }
    assert_eq!(files.last(), Some(&"SerialLogger.sv"));
    for name in [
        "ByteLane.sv",
        "MergeBytes.sv",
        "ByteMaskedRam.sv",
        "StreamSyncFifo.sv",
        "StreamRoundRobinArbiter.sv",
    ] {
        assert!(files.contains(&name), "{name}: {filelist}");
    }
    for file in files {
        assert!(dir.join(file).is_file());
    }
    lint_filelist(&dir, "filelist.f");
}

const GENERATED: &str = r#"
cell A(y: out Bit) { y := 0 }
cell B(y: out Bit) { y := 1 }
cell Hidden(y: out Bit) { y := 1 }
cell Top<N: nat = 4, E: bool = true,>(y: out [N] Bit) {
    if E {
        let then_lanes = for i in 0..N {
            place A(y: y[i])
        }
    } else {
        let else_lanes = for j in 0..N {
            place B(y: y[j])
        }
    }
}
"#;

#[test]
fn nested_generate_is_legal_and_keeps_both_possible_implementations() {
    let project = TestProject::new();
    project.write("top.syl", GENERATED);
    success(&project.run(
        ".",
        &[
            "emit",
            "--top",
            "Top",
            "--out-dir",
            "sv",
            "top.syl",
            "--source-comments",
        ],
    ));
    let dir = project.0.join("sv");
    assert_eq!(
        fs::read_to_string(dir.join("filelist.f")).unwrap(),
        "A.sv\nB.sv\nTop.sv\n"
    );
    let top = fs::read_to_string(dir.join("Top.sv")).unwrap();
    assert_eq!(
        top.lines().filter(|line| line.trim() == "generate").count(),
        1
    );
    assert_eq!(
        top.lines()
            .filter(|line| line.trim().starts_with("for ("))
            .count(),
        2
    );
    lint_filelist(&dir, "filelist.f");
}

#[test]
fn selected_files_keep_the_same_order_as_combined_rtl_for_finite_recursion() {
    let project = TestProject::new();
    project.write(
        "main.syl",
        r#"
cell A<N: nat = 2,>(x: in Bit, y: out Bit) {
    if N > 1 {
        const REST: nat = N - 1
        let recurse = place A<REST>(x: x, y: y)
    } else {
        y := x
    }
}
cell B(x: in Bit, y: out Bit) { y := x }
cell Selected(x: in Bit, y: out Bit, z: out Bit) {
    let first = place A<2>(x: x, y: y)
    let last = place B(x: x, y: z)
}
"#,
    );
    let out = project.run(".", &["emit", "--top", "Selected", "main.syl"]);
    success(&out);
    let combined = String::from_utf8(out.stdout).unwrap();
    success(&project.run(
        ".",
        &["emit", "--top", "Selected", "--out-dir", "rtl", "main.syl"],
    ));
    let dir = project.0.join("rtl");
    let list = fs::read_to_string(dir.join("filelist.f")).unwrap();
    assert_eq!(list, "A.sv\nB.sv\nSelected.sv\n");
    let modules = combined
        .lines()
        .filter_map(|line| line.strip_prefix("module "))
        .map(|line| format!("{}.sv", line.split_whitespace().next().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(modules, list.lines().collect::<Vec<_>>());
    lint_filelist(&dir, "filelist.f");
}
