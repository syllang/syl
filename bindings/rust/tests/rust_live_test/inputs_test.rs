use super::skid;
use syltest::{Design, Error, Result, Step};
use tempfile::tempdir;

#[test]
fn exact_input_aliases_support_atomic_drives_and_record_physical_names() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("aliases.jsonl");
    let design = skid();
    let mut dut = design.simulator().record(&trace).open()?;
    dut.reset()?;
    dut.poke("up_payload", 1)?;
    dut.poke("up.payload", 17)?;
    assert_eq!(dut.peek("up_payload")?.as_u64()?, 17);
    let before = (dut.step_count(), dut.cycle());
    for other in ["up_payload", "CheckedSkid.up.payload"] {
        let duplicate = Step::new()
            .drive("up.payload", 18)
            .drive(other, 19)
            .clock("clk");
        assert!(matches!(dut.apply(duplicate), Err(Error::Invalid(_))));
    }
    for name in [
        "down.payload",
        "CheckedSkid.clk",
        "buffered.up.payload",
        "buffered.head",
    ] {
        let invalid = Step::new()
            .drive("up.payload", 20)
            .drive(name, 0)
            .clock("clk");
        let err = dut.apply(invalid).unwrap_err();
        assert_eq!(err.failure().unwrap().code, "invalid");
    }
    assert_eq!((dut.step_count(), dut.cycle()), before);
    assert_eq!(dut.peek("up.payload")?.as_u64()?, 17);
    dut.apply(
        Step::new()
            .drive("up.valid", true)
            .drive("down.ready", false)
            .drive("examples.formal.checked_skid.CheckedSkid.up.payload", 34)
            .clock("clk")
            .expect("down.payload", 34),
    )?;
    dut.close()?;
    let frames = std::fs::read_to_string(&trace)?
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    // Physical pins require no discovery. Repeated aliases reuse the exact binding.
    assert!(
        frames[1..=3]
            .iter()
            .all(|row| row["request"]["op"] == "step")
    );
    assert_eq!(
        frames
            .iter()
            .filter(|r| r["request"]["paths"] == serde_json::json!(["up.payload"]))
            .count(),
        1
    );
    assert!(
        frames
            .iter()
            .any(|r| r["request"]["drive"]["up_payload"] == "100010")
    );
    assert!(design.simulator().replay(trace)?.failure.is_none());
    Ok(())
}

#[test]
fn a_dotted_child_name_cannot_drive_a_similarly_named_flat_input() -> Result<()> {
    let tmp = tempdir()?;
    let file = tmp.path().join("collision_test.syl");
    std::fs::write(
        &file,
        r#"
cell Child(a: in Bit) -> head: Bit { head := a }
cell Outer(buffered_head: in Bit) -> q: Bit {
    let buffered = place Child(a: buffered_head)
    q := buffered
}
"#,
    )?;
    let mut dut = Design::new(file, "Outer").sim()?;
    let info = dut.describe_many(["buffered_head", "buffered.head"])?;
    assert_ne!(info[0].path, info[1].path);
    dut.poke("Outer.buffered_head", 1)?;
    assert!(dut.poke("buffered.head", 0).is_err());
    assert_eq!(dut.step_count(), 1);
    assert!(dut.peek("q")?.as_bool()?);
    dut.close()
}
