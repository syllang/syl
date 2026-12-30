//! Real solver checks. Explicitly enable formal-tests and provide sylc, SBY and Z3.
use std::path::{Path, PathBuf};
use syltest::{
    Design, Error, Result,
    formal::{Formal, Property, ReplayStatus, Solver, Status, bits, port, uint},
};
use tempfile::tempdir;

fn project(file: &str, top: &str) -> Design {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Design::new(format!("examples/{file}.syl"), top).cwd(root)
}

fn job<'a>(design: &'a Design, dir: PathBuf) -> Formal<'a> {
    design
        .formal()
        .depth(8)
        .solver(Solver::Z3)
        .timeout(30)
        .out_dir(dir)
}

#[test]
fn inductive_proof_and_bounded_prefix_are_distinct() -> Result<()> {
    let tmp = tempdir()?;
    let design = project("formal/checked_skid", "CheckedSkid");
    let proof = job(&design, tmp.path().join("proof"))
        .assume_stream("up")
        .prove()?;
    proof.require(Status::Proved)?;
    assert_eq!(proof.raw["assertions"].as_array().unwrap().len(), 2);
    assert!(proof.out_dir.join("result.json").is_file());
    let bounded = job(&design, tmp.path().join("bound"))
        .assume_stream("up")
        .bmc()?;
    bounded.require(Status::Bounded)?;
    assert!(matches!(
        bounded.require(Status::Proved),
        Err(Error::Verdict(_))
    ));
    Ok(())
}

#[test]
fn stream_cover_distinguishes_an_insufficient_bound() -> Result<()> {
    let tmp = tempdir()?;
    let design = project("formal/checked_skid", "CheckedSkid");
    let cover = job(&design, tmp.path().join("cover"))
        .assume_stream("up")
        .cover_stream("down")?;
    cover.require(Status::Covered)?;
    assert_eq!(cover.raw["cover_cycle"], 4);
    let short = job(&design, tmp.path().join("short"))
        .assume_stream("up")
        .depth(3)
        .cover_stream("down")?;
    short.require(Status::Unreached)?;
    assert!(!short.stderr.is_empty());
    assert!(short.counterexample().is_err());
    Ok(())
}

#[test]
fn solver_failure_replays_and_wrong_instance_is_rejected() -> Result<()> {
    let tmp = tempdir()?;
    let target = project("verification/backpressure_test", "BackpressureProbe");
    let broken = target.clone().param("INJECT", true);
    let report = job(&broken, tmp.path().join("counterexample")).bmc()?;
    let example = report.counterexample()?;
    assert!(example.stimulus.is_file());
    assert_eq!(example.failure.path, "BackpressureProbe.assert[0]");
    assert!(report.stderr.contains("E_FORMAL_ASSERTION"));
    let waveform = tmp.path().join("check.vcd");
    let steps = tmp.path().join("check.json");
    let replay = broken
        .witness(&example.witness)
        .vcd(&waveform)
        .stimulus_out(&steps)
        .run()?;
    assert_eq!(replay.reproduced()?, &example.failure);
    assert!(waveform.is_file());
    assert_eq!(std::fs::read(steps)?, std::fs::read(&example.stimulus)?);
    let invalid = target.param("INJECT", false).replay(&example.witness)?;
    assert_eq!(invalid.status, ReplayStatus::Invalid);
    assert!(invalid.reproduced().is_err());
    Ok(())
}

fn delay() -> Design {
    project("std/pipeline", "DelayStage").param("T_WIDTH", 8)
}

#[test]
fn a_non_stalled_edge_captures_the_previous_payload() -> Result<()> {
    let tmp = tempdir()?;
    let design = delay();
    let capture = Property::assert("captured", port("delayed").eq(port("payload").past()))
        .when(!port("stall").past());
    let proof = job(&design, tmp.path().join("capture"))
        .property(capture)
        .reset_cycles(2)
        .prove()?;
    proof.require(Status::Proved)?;
    assert_eq!(proof.raw["assertions"][0], "property.captured");
    assert!(proof.out_dir.join("properties.json").is_file());
    Ok(())
}

#[test]
fn a_reversed_host_property_has_a_portable_counterexample() -> Result<()> {
    let tmp = tempdir()?;
    let design = delay();
    let wrong = Property::assert("reversed", port("delayed").neq(port("payload").past()))
        .when(!port("stall").past());
    let report = job(&design, tmp.path().join("wrong"))
        .property(wrong)
        .bmc()?;
    let example = report.counterexample()?;
    assert_eq!(example.failure.path, "property.reversed");
    assert_eq!(example.failure.cycle, 3);
    let replay = design.replay(&example.witness)?;
    assert_eq!(replay.reproduced()?, &example.failure);
    assert_eq!(
        replay.raw["failure"]["properties_sha256"],
        report.raw["properties_sha256"]
    );
    Ok(())
}

#[test]
fn named_cover_and_input_assumption_are_checked_by_the_solver() -> Result<()> {
    let tmp = tempdir()?;
    let design = delay();
    let cover = job(&design, tmp.path().join("reach"))
        .assume("enabled", !port("stall"))
        .cover_named(
            "received",
            port("valid").and(port("delayed").eq(uint(17, 8)?)),
        )?;
    cover.require(Status::Covered)?;
    let unreachable = job(&design, tmp.path().join("never"))
        .assume("blocked", port("stall"))
        .cover("valid")?;
    unreachable.require(Status::Unreached)?;
    Ok(())
}

#[test]
fn bad_assumptions_are_not_solver_failures() -> Result<()> {
    let tmp = tempdir()?;
    let design = delay();
    let result = job(&design, tmp.path().join("reject"))
        .assume("invalid", port("valid"))
        .assert("always", bits("1"))
        .bmc();
    assert!(matches!(result, Err(Error::Process { .. })), "{result:?}");
    Ok(())
}

#[test]
fn a_combined_false_enable_preserves_the_counterexample() -> Result<()> {
    let tmp = tempdir()?;
    let design = delay();
    let assumption = Property::assume("hold", port("stall"));
    let repeated = job(&design, tmp.path().join("repeated"))
        .property(assumption.clone().when(bits("0")).when(bits("1")))
        .assert("claim", port("stall"))
        .prove();
    assert!(matches!(repeated, Err(Error::Invalid(_))));
    assert!(!tmp.path().join("repeated").exists());
    let combined = job(&design, tmp.path().join("combined"))
        .property(assumption.when(bits("0").and(bits("1"))))
        .assert("claim", port("stall"))
        .prove()?;
    assert_eq!(combined.counterexample()?.failure.path, "property.claim");
    Ok(())
}

#[test]
fn saved_defaults_survive_a_compiler_verified_relocation() -> Result<()> {
    let tmp = tempdir()?;
    let root = tmp.path();
    let source = "saved_test.syl";
    std::fs::write(
        root.join(source),
        r#"
cell Top<W: nat = 8, INVERT: bool = false>(
    clk: in Clock, rst: in Reset, d: in UInt<W>,
) -> q: UInt<W> {
    reg held: UInt<W> reset(rst, 0)
    next held := d
    q := held
}
"#,
    )?;
    let saved = "params_test.json";
    let output =
        std::process::Command::new(std::env::var_os("SYLC").unwrap_or_else(|| "sylc".into()))
            .current_dir(root)
            .args([
                "instance",
                source,
                "--top",
                "Top",
                "--param",
                "INVERT=true",
                "--out",
                saved,
            ])
            .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::create_dir(root.join("moved"))?;
    std::fs::rename(root.join(source), root.join("moved").join(source))?;
    let design = Design::from_instance("moved/saved_test.syl", saved).cwd(root);
    let job = job(&design, root.join("proof"));
    let capture = port("q").eq(port("d").past());
    let report = job.clone().assert("capture", capture.clone()).prove()?;
    report.require(Status::Proved)?;
    assert_eq!(report.raw["top"], "moved.saved_test.Top");
    assert_eq!(
        report.raw["parameters"],
        serde_json::json!({"W":8,"INVERT":true})
    );
    let bad = job
        .out_dir(root.join("failure"))
        .assert("wrong", !capture)
        .bmc()?;
    let example = bad.counterexample()?;
    assert_eq!(
        design.replay(&example.witness)?.reproduced()?,
        &example.failure
    );
    Ok(())
}
