use super::{root, skid};
use syltest::{Design, Error, Result, Step};
use tempfile::tempdir;

#[test]
fn mismatch_terminates_and_replays_through_the_first_failure() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("failure.jsonl");
    let design = skid();
    let mut dut = design.simulator().record(&trace).open()?;
    dut.reset()?;
    assert!(dut.peek("missing").is_err());
    let err = dut.expect("buffered.head", 1).unwrap_err();
    let failure = err.failure().unwrap();
    assert_eq!(failure.code, "mismatch");
    assert_eq!(failure.phase, "expect");
    assert_eq!(failure.expected.as_deref(), Some("00000001"));
    assert_eq!(failure.actual.as_deref(), Some("00000000"));
    assert!(!dut.is_open());
    assert!(matches!(dut.step(), Err(Error::Closed)));
    let replay = design.simulator().replay(&trace)?;
    assert_eq!(replay.failure.as_ref(), Some(failure));
    assert_eq!(replay.cycle, dut.cycle());
    assert_eq!(replay.steps, dut.step_count());
    Ok(())
}

#[test]
fn assertion_does_not_commit_the_failing_edge() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("assertion.jsonl");
    let design = Design::new(
        "examples/verification/backpressure_test.syl",
        "BackpressureProbe",
    )
    .cwd(root())
    .param("INJECT", true);
    let mut dut = design.simulator().record(&trace).open()?;
    dut.reset()?;
    let err = dut
        .apply(
            Step::new()
                .drive("active", 1)
                .drive("ready", 0)
                .clock("clk")
                .repeat(10),
        )
        .unwrap_err();
    let f = err.failure().unwrap();
    assert_eq!((f.code.as_str(), f.phase.as_str()), ("assertion", "rising"));
    assert_eq!(f.cycle, 2);
    assert_eq!(f.attempted_cycle, Some(3));
    assert_eq!(f.path.as_deref(), Some("BackpressureProbe.assert[0]"));
    assert_eq!(design.simulator().replay(&trace)?.failure.as_ref(), Some(f));
    Ok(())
}

#[test]
fn replay_rejects_changed_observations_and_incomplete_files() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("pass.jsonl");
    let design = skid();
    let mut dut = design.simulator().record(&trace).open()?;
    dut.reset()?;
    dut.peek("buffered.head")?;
    dut.close()?;
    assert!(design.simulator().replay(&trace)?.failure.is_none());
    let original = std::fs::read_to_string(&trace)?;
    assert!(design.simulator().record(&trace).open().is_err());
    assert_eq!(std::fs::read_to_string(&trace)?, original);
    std::fs::write(&trace, original.replace("00000000", "00000001"))?;
    assert!(matches!(
        design.simulator().replay(&trace),
        Err(Error::Recording(_))
    ));
    let truncated = original.lines().take(2).collect::<Vec<_>>().join("\n") + "\n";
    std::fs::write(&trace, truncated)?;
    assert!(matches!(
        design.simulator().replay(&trace),
        Err(Error::Recording(_))
    ));
    Ok(())
}

#[test]
fn shared_recordings_reject_duplicate_keys_and_non_equivalent_json() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("session.jsonl");
    let design = skid();
    let mut dut = design.simulator().record(&trace).open()?;
    dut.apply(
        Step::new()
            .drive("rst", 1)
            .clock("clk")
            .read("buffered.full"),
    )?;
    dut.close()?;
    let original = std::fs::read_to_string(&trace)?;
    assert_eq!(original.lines().count(), 3);
    for altered in [
        original.replacen(r#""ready":{"#, r#""ready":null,"ready":{"#, 1),
        original.replacen(r#""op":"step""#, r#""op":"peek","op":"step""#, 1),
        original.replacen(r#""rst":"1""#, r#""rst":"0","rst":"1""#, 1),
        original.replacen(r#""ok":true"#, r#""ok":false,"ok":true"#, 1),
        original.replacen(r#""ok":true"#, r#""ok":1"#, 1),
        original.replacen(r#""end":1"#, r#""end":99,"end":1"#, 1),
        original.replacen(r#""end":1"#, r#""end":false"#, 1),
        original.replacen(r#""end":1"#, r#""end":0"#, 1),
        format!("{original}\n"),
    ] {
        assert_ne!(altered, original);
        std::fs::write(&trace, &altered)?;
        assert!(
            matches!(design.simulator().replay(&trace), Err(Error::Recording(_))),
            "{altered}"
        );
    }
    Ok(())
}

#[test]
fn recordings_bind_the_source_and_simulator_options() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("source.jsonl");
    let file = tmp.path().join("logic_test.syl");
    let source = "cell Logic(a: in Bit, y: out Bit) { y := a }\n";
    std::fs::write(&file, source)?;
    let design = Design::new(&file, "Logic");
    let mut dut = design.simulator().record(&trace).open()?;
    dut.poke("a", 1)?;
    dut.expect("y", 1)?;
    dut.close()?;
    assert!(matches!(
        design.simulator().strict_unique().replay(&trace),
        Err(Error::Recording(_))
    ));
    assert!(matches!(
        design.simulator().fail_on_x().replay(&trace),
        Err(Error::Recording(_))
    ));
    // Same interface and same observed values, different logic.
    std::fs::write(&file, source.replace("y := a", "y := a or a"))?;
    assert!(matches!(
        design.simulator().replay(&trace),
        Err(Error::Recording(_))
    ));
    Ok(())
}

#[test]
fn rust_assertion_leaves_the_completed_simulator_prefix_replayable() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("rust_panic.jsonl");
    let design = skid();
    let result = std::panic::catch_unwind(|| -> Result<()> {
        let mut dut = design.simulator().record(&trace).open()?;
        dut.reset()?;
        assert_eq!(dut.peek("buffered.head")?.as_u64()?, 17);
        Ok(())
    });
    assert!(result.is_err());
    let replay = design.simulator().replay(&trace)?;
    assert_eq!((replay.steps, replay.cycle), (2, 1));
    assert!(replay.failure.is_none());
    Ok(())
}
