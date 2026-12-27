use super::*;
use std::os::unix::fs::PermissionsExt;

fn executable(project: &Project, tool: &str, body: &str) {
    project.write(tool, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(
        project.0.path().join(tool),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

fn cover(probe: &str, job: &str, expected: &str) -> (Project, Value) {
    let p = Project::new(SIMPLE);
    for tool in ["yosys", "yosys-smtbmc", "yices-smt2"] {
        executable(&p, tool, "exit 1");
    }
    executable(
        &p,
        "sby",
        &format!("if [ \"$1\" = --version ]; then\n{probe}\nexit 0\nfi\n{job}"),
    );
    let out = p
        .command(&[
            "cover",
            "--goal",
            "y",
            "--top",
            "Top",
            "--out-dir",
            "job",
            "--timeout",
            "1",
        ])
        .env("PATH", p.0.path())
        .output()
        .unwrap();
    (p, result(&out, expected, false))
}

#[test]
fn cover_assert_is_requested_from_sby_055_onward() {
    for (version, explicit) in [
        ("v0.51-6-gff98e51", false),
        ("v0.54", false),
        ("v0.55", true),
        ("v0.69", true),
        ("v1.0.0", true),
    ] {
        let (p, _) = cover(
            &format!("echo 'SBY {version}'"),
            "/bin/mkdir run; echo UNKNOWN 4 0 >run/status; exit 4",
            "unknown",
        );
        let config = p.read("job/formal.sby");
        assert_eq!(config.contains("cover_assert on\n"), explicit, "{version}");
        assert!(config.contains("select -assert-count 1 t:$assert"));
    }
}

#[test]
fn invalid_or_hung_sby_version_probe_cannot_launch_cover() {
    for (probe, expected) in [
        ("echo 'unversioned SBY'", "error"),
        ("echo 'SBY v0-55'", "error"),
        ("echo 'SBY v0.69'; exit 2", "error"),
        ("exec /bin/sleep 15", "timeout"),
    ] {
        let (p, _) = cover(probe, "echo unexpected >started", expected);
        assert!(!p.0.path().join("job/started").exists());
        assert!(p.read("job/formal.sby").contains("cover_assert on\n"));
    }
}

#[test]
fn successful_cover_summary_without_smt_assertions_still_fails() {
    let (_, verdict) = cover(
        "echo 'SBY v0.69'",
        r#"
        /bin/mkdir -p run/engine_0 run/model
        echo 'PASS 0 0' >run/status
        echo 'engine_0 (smtbmc --presat yices) returned pass' >run/PASS
        echo '; yosys-smt2-cover 0 witness harness.sv:2' >run/model/design_smt2.smt2
    "#,
        "error",
    );
    assert!(
        verdict["message"]
            .as_str()
            .unwrap()
            .contains("expected assertions")
    );
}
