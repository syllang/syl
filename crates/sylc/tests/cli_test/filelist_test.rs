use super::*;

#[test]
fn multi_file_emission_rewrites_expanded_instances_and_preserves_sources() {
    let project = TestProject::new();
    project.write(
        "a.syl",
        "cell Fifo(x: out Bit) { x := 1 }\ncell Left(x: out Bit) { let f = place Fifo(x: x) }\n",
    );
    project.write(
        "b.syl",
        "cell Fifo(z: out Bit) { z := 0 }\ncell Right(z: out Bit) { let f = place Fifo(z: z) }\n",
    );
    project.write("top.syl", "use a.Left\nuse b.Right\ncell Top(x: out Bit, z: out Bit) {\nlet one = inplace Left(x: x)\nlet two = inplace Right(z: z)\n}\n");
    success(&project.run(
        ".",
        &["emit", "top.syl", "--out-dir", "sv", "--source-comments"],
    ));
    let read = |name: &str| fs::read_to_string(project.0.join(name)).unwrap();
    let top = read("sv/Top.sv");
    assert!(top.contains("a__Fifo one_f_inst (.x(x));"));
    assert!(top.contains("b__Fifo two_f_inst (.z(z));"));
    assert!(top.contains("top.syl:3\nmodule Top"));
    assert!(top.contains("a.syl:2 (via Left:one)"));
    assert!(read("sv/a__Fifo.sv").contains("// syl: a.Fifo"));
    let list = read("sv/filelist.f");
    for child in ["a__Fifo.sv", "b__Fifo.sv"] {
        assert!(list.find(child).unwrap() < list.find("Top.sv").unwrap());
    }
    success(&project.run(
        ".",
        &[
            "--out-dir",
            "sv",
            "--filelist",
            "sv/custom.f",
            "b.syl",
            "a.syl",
            "top.syl",
        ],
    ));
    assert!(!read("sv/Top.sv").contains("// source:"));
    assert!(read("sv/Top.sv").contains("a__Fifo one_f_inst"));
    assert!(read("sv/custom.f").lines().any(|line| line == "Top.sv"));
}

#[test]
fn verilator_lints_dependency_ordered_filelist() {
    let project = TestProject::new();
    project.write(
        "top.syl",
        "cell Top(x: out Bit) { let f = place Child(x: x) }\ncell Child(x: out Bit) { x := 0 }\n",
    );
    success(&project.run(".", &["--out-dir", "sv", "--source-comments", "top.syl"]));
    assert_eq!(
        fs::read_to_string(project.0.join("sv/filelist.f")).unwrap(),
        "Child.sv\nTop.sv\n"
    );
    lint_filelist(&project.0.join("sv"), "filelist.f");
}

#[test]
fn custom_filelist_quotes_module_paths_with_spaces() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    success(&project.run(
        ".",
        &[
            "emit",
            "--out-dir",
            "generated sv",
            "--filelist",
            "custom.f",
            "top.syl",
        ],
    ));
    let module = project.0.join("generated sv/Top.sv");
    assert_eq!(
        fs::read_to_string(project.0.join("custom.f")).unwrap(),
        format!(
            "\"{}\"\n",
            module.display().to_string().replace('\\', "\\\\")
        )
    );
    lint_filelist(&project.0, "custom.f");
}

#[cfg(unix)]
#[test]
fn custom_filelist_rejects_symlinks_to_module_outputs() {
    let project = TestProject::new();
    project.write("top.syl", CLEAN);
    std::os::unix::fs::symlink("sv/Top.sv", project.0.join("custom.f")).unwrap();
    let module = project.0.join("sv/Top.sv");
    for existing in [false, true] {
        if existing {
            fs::write(&module, "previous output").unwrap();
        }
        let output = project.run(
            ".",
            &["--out-dir", "sv", "--filelist", "custom.f", "top.syl"],
        );
        failure(&output);
        assert!(String::from_utf8_lossy(&output.stderr).contains("filelist path collides"));
        if existing {
            assert_eq!(fs::read_to_string(&module).unwrap(), "previous output");
        } else {
            assert!(!module.exists());
        }
    }
}
