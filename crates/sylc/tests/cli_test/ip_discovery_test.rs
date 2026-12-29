use super::*;

const MAP: &str = r#"schema_version = 1
name = "LedCsr"
address_width = 8
data_width = 32
[[registers]]
name = "control"
offset = 0
fields = [{ name = "enable", lsb = 0, width = 1, access = "rw", reset = 0 }]
"#;

fn has_verilator() -> bool {
    Command::new("verilator")
        .arg("--version")
        .output()
        .is_ok_and(|r| r.status.success())
}

fn fixture() -> TestProject {
    let p = TestProject::new();
    p.write(
        "app/syl.toml",
        "schema_version=1\n[dependencies]\ncore={path='vendor/chip IP'}\nleaf={path='vendor/leaf'}\n",
    );
    p.write(
        "app/vendor/chip IP/syl.toml",
        "schema_version=1\n[project]\nname='core'\nversion='1.0.0'\n[ip]\nfiles=['led.toml','core.sv']\n",
    );
    p.write("app/vendor/chip IP/led.toml", MAP);
    p.write(
        "app/vendor/chip IP/core.sv",
        "module Core(input a, output y); Leaf stage(.a(a), .y(y)); endmodule\n",
    );
    p.write(
        "app/vendor/leaf/syl.toml",
        "schema_version=1\n[project]\nname='leaf'\nversion='1.0.0'\n[ip]\nfiles=['leaf.sv']\n",
    );
    p.write(
        "app/vendor/leaf/leaf.sv",
        "module Leaf(input a, output y); assign y = a; endmodule\n",
    );
    p
}

fn update(project: &TestProject, cwd: &str) {
    success(&project.run(cwd, &["deps", "update", "--offline"]));
}

fn error(output: Output, code: &str) {
    failure(&output);
    let diagnostics = report(&output);
    assert_eq!(diagnostics["diagnostics"][0]["code"], code, "{diagnostics}");
}

#[test]
fn csr_uses_the_project_pin_even_when_the_vendor_has_its_own_lock() {
    let project = fixture();
    let package = "app/vendor/chip IP";
    let check = [
        "csr",
        "vendor/chip IP/led.toml",
        "--check",
        "--diagnostics-format=json",
    ];
    update(&project, "app");
    success(&project.run("app", &check));
    success(&project.run("", &["csr", "app/vendor/chip IP/led.toml", "--check"]));
    assert!(!project.0.join(package).join("syl.lock").exists());

    let lock = project.0.join("app/syl.lock");
    let initial = fs::read(&lock).unwrap();
    project.write("app/vendor/chip IP/led.toml", &format!("{MAP}\n"));
    update(&project, package);
    error(project.run("app", &check), "E_DEPENDENCY_LOCK");
    assert_eq!(fs::read(&lock).unwrap(), initial);
    fs::remove_file(&lock).unwrap();
    error(project.run("app", &check), "E_DEPENDENCY_LOCK");
    assert!(!lock.exists());

    // Editing a package directly, or naming its manifest, selects that package.
    success(&project.run(package, &["csr", "led.toml", "--check"]));
    success(&project.run(
        "app",
        &[
            "--manifest",
            "vendor/chip IP/syl.toml",
            "csr",
            "vendor/chip IP/led.toml",
            "--check",
        ],
    ));
}

#[test]
fn external_package_and_independent_nested_projects_keep_distinct_ownership() {
    let p = fixture();
    p.write(
        "other/syl.toml",
        "schema_version=1\n[dependencies]\ncore={path='../app/vendor/chip IP'}\n",
    );
    update(&p, "other");
    success(&p.run(
        "other",
        &["csr", "../app/vendor/chip IP/led.toml", "--check"],
    ));
    p.write("app/syl.toml", "[broken");
    p.write(
        "app/nested/syl.toml",
        "schema_version=1\n[ip]\nfiles=['led.toml']\n",
    );
    p.write("app/nested/led.toml", MAP);
    update(&p, "app/nested");
    success(&p.run("app", &["csr", "nested/led.toml", "--check"]));
    success(&p.run("", &["csr", "app/nested/led.toml", "--check"]));
    p.write("app/nested/led.toml", &format!("{MAP}\n"));
    error(
        p.run(
            "app",
            &[
                "csr",
                "nested/led.toml",
                "--check",
                "--diagnostics-format=json",
            ],
        ),
        "E_DEPENDENCY_LOCK",
    );
}

#[test]
fn standalone_tools_ignore_unrelated_manifests_in_the_working_directory() {
    let p = TestProject::new();
    p.write("unrelated/syl.toml", "[broken");
    p.write("standalone/led.toml", MAP);
    success(&p.run("unrelated", &["csr", "../standalone/led.toml", "--check"]));
    if has_verilator() {
        p.write(
            "standalone/device.sv",
            "module Device(input a,output y); assign y=a; endmodule\n",
        );
        success(&p.run(
            "unrelated",
            &[
                "import-sv",
                "../standalone/device.sv",
                "--top",
                "Device",
                "--out-dir",
                "out",
            ],
        ));
        assert!(p.0.join("unrelated/out/Syl_Device.json").is_file());
    }
    assert!(!p.0.join("unrelated/syl.lock").exists());
}

#[test]
fn sv_sources_from_unrelated_or_partially_pinned_projects_still_require_a_manifest() {
    let p = fixture();
    update(&p, "app");
    p.write("app/separate/syl.toml", "");
    for other in [
        "separate/spare.sv",
        "vendor/leaf/extra.sv",
        "vendor/chip IP/extra.sv",
    ] {
        p.write(&format!("app/{other}"), "module Spare; endmodule\n");
        error(
            p.run(
                "app",
                &[
                    "import-sv",
                    "vendor/chip IP/core.sv",
                    other,
                    "--top",
                    "Core",
                    "--out-dir",
                    "generated",
                    "--diagnostics-format=json",
                ],
            ),
            "E_CLI",
        );
        assert!(!p.0.join("app/generated").exists());
    }
}

#[test]
fn fresh_vendor_lock_cannot_override_the_consumers_stale_ip_pin() {
    let p = fixture();
    update(&p, "app");
    p.write(
        "app/vendor/leaf/leaf.sv",
        "module Leaf(input a,output y); assign y=~a; endmodule\n",
    );
    update(&p, "app/vendor/leaf");
    success(&p.run("app/vendor/leaf", &["deps", "check", "--offline"]));
    let args = [
        "import-sv",
        "vendor/leaf/../leaf/leaf.sv",
        "--top",
        "Leaf",
        "--out-dir",
        "generated",
        "--diagnostics-format=json",
    ];
    error(p.run("app", &args), "E_DEPENDENCY_LOCK");
    assert!(!p.0.join("app/generated").exists());
}

#[test]
fn a_project_wrapper_selects_its_sibling_package_pins_from_another_directory() {
    let p = fixture();
    p.write(
        "board/syl.toml",
        "schema_version=1\n[dependencies]\nleaf={path='../app/vendor/leaf'}\n",
    );
    p.write(
        "board/wrap.sv",
        "module Wrap(input a,output y); Leaf u(.a(a),.y(y)); endmodule\n",
    );
    update(&p, "board");
    if !has_verilator() {
        return;
    }
    success(&p.run(
        "board",
        &[
            "import-sv",
            "../app/vendor/leaf/leaf.sv",
            "wrap.sv",
            "--top",
            "Wrap",
            "--out-dir",
            "bindings",
        ],
    ));
    success(&p.run(
        "",
        &[
            "import-sv",
            "app/vendor/leaf/leaf.sv",
            "board/wrap.sv",
            "--top",
            "Wrap",
            "--out-dir",
            "board/bindings",
            "--check",
        ],
    ));
}

#[test]
fn multi_package_import_checks_the_same_root_pins_from_inside_and_outside() {
    let p = fixture();
    let import = |cwd, prefix: &str, check| {
        let core = format!("{prefix}vendor/chip IP/core.sv");
        let leaf = format!("{prefix}vendor/leaf/leaf.sv");
        let dir = format!("{prefix}src/rtl");
        let mut args = vec![
            "import-sv",
            &leaf,
            &core,
            "--top",
            "Core",
            "--out-dir",
            &dir,
            "--diagnostics-format=json",
        ];
        if check {
            args.push("--check");
        }
        p.run(cwd, &args)
    };
    error(import("app", "", false), "E_DEPENDENCY_LOCK");
    assert!(!p.0.join("app/src/rtl").exists());
    if !has_verilator() {
        return;
    }
    update(&p, "app");
    let original_lock = fs::read(p.0.join("app/syl.lock")).unwrap();
    // A destination is never an input to project discovery.
    p.write("app/src/syl.toml", "[broken");
    success(&import("app", "", false));
    let binding = p.0.join("app/src/rtl/Syl_Core.json");
    let original_binding = fs::read(&binding).unwrap();
    success(&import("", "app/", true));
    success(&import("app", "", true));
    p.write(
        "app/vendor/leaf/leaf.sv",
        "module Leaf(input a,output y); assign y=~a; endmodule\n",
    );
    error(import("", "app/", false), "E_DEPENDENCY_LOCK");
    assert_eq!(fs::read(binding).unwrap(), original_binding);
    assert_eq!(fs::read(p.0.join("app/syl.lock")).unwrap(), original_lock);
    for dir in ["chip IP", "leaf"] {
        assert!(!p.0.join("app/vendor").join(dir).join("syl.lock").exists());
    }
}
