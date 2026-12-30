use super::root;
use syltest::{Design, Error, Result, Step};
use tempfile::tempdir;

#[test]
fn fifo_memory_reads_preserve_time_and_unknown_words() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("memory.jsonl");
    let design = Design::new("examples/std/fifo.syl", "SyncFifo")
        .cwd(root())
        .param("T_WIDTH", 8)
        .param("DEPTH", 4);
    let mut dut = design.simulator().record(&trace).open()?;
    assert_eq!(dut.memory("storage", 0)?.bits(), "xxxxxxxx");
    assert_eq!((dut.step_count(), dut.cycle()), (0, 0));
    dut.reset()?;
    dut.apply(
        Step::new()
            .drive("push", true)
            .drive("pop", false)
            .drive("wdata", 17)
            .clock("clk")
            .expect("rdata", 17),
    )?;
    let before = (dut.step_count(), dut.cycle());
    assert_eq!(dut.memory("SyncFifo.storage", 0)?.as_u64()?, 17);
    assert_eq!(dut.memory("std.fifo.SyncFifo.storage", 0)?.as_u64()?, 17);
    assert!(dut.memory("other.SyncFifo.storage", 0).is_err());
    let contents = dut.read_memory("storage", 0, 4)?;
    assert_eq!(contents[0].bits(), "00010001");
    assert_eq!(contents.len(), 4);
    assert!(contents[1..].iter().all(|v| v.bits() == "xxxxxxxx"));
    for (path, address, count) in [
        ("storage", 4, 1),
        ("storage", 3, 2),
        ("storage", 0, 0),
        ("storage", 0, 257),
        ("missing", 0, 1),
    ] {
        assert!(dut.read_memory(path, address, count).is_err());
    }
    assert_eq!((dut.step_count(), dut.cycle()), before);
    assert_eq!(dut.peek("count")?.as_u64()?, 1);
    dut.close()?;
    let replay = design.simulator().replay(&trace)?;
    assert_eq!((replay.steps, replay.cycle), before);
    assert!(replay.failure.is_none());
    let source = std::fs::read_to_string(&trace)?;
    assert!(source.contains(r#""op":"memory""#));
    std::fs::write(&trace, source.replace("xxxxxxxx", "00000000"))?;
    assert!(matches!(
        design.simulator().replay(&trace),
        Err(Error::Recording(_))
    ));
    Ok(())
}

#[test]
fn replay_detects_a_changed_unobserved_memory_word() -> Result<()> {
    let tmp = tempdir()?;
    let overlay = tmp.path().join("fifo.hex");
    let trace = tmp.path().join("memory_overlay.jsonl");
    let design = Design::new("examples/std/fifo.syl", "SyncFifo")
        .cwd(root())
        .param("T_WIDTH", 8)
        .param("DEPTH", 4);
    std::fs::write(&overlay, "12 34\n")?;
    let simulator = design.simulator().mem_init("storage", &overlay);
    let mut dut = simulator.clone().record(&trace).open()?;
    assert_eq!(dut.memory("storage", 0)?.as_u64()?, 0x12);
    dut.close()?;
    assert!(simulator.clone().replay(&trace)?.failure.is_none());
    std::fs::write(&overlay, "12 56\n")?;
    assert!(matches!(simulator.replay(&trace), Err(Error::Recording(_))));
    Ok(())
}

#[test]
fn initial_memory_reads_skip_output_checks_and_rejections_do_not_advance() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("initial_memory.jsonl");
    let design = Design::new("examples/std/fifo.syl", "SyncFifo")
        .cwd(root())
        .param("T_WIDTH", 8)
        .param("DEPTH", 4);
    let sim = design.simulator().fail_on_x();
    let mut dut = sim.clone().record(&trace).open()?;
    #[cfg(target_pointer_width = "64")]
    assert!(matches!(
        dut.memory("storage", 1usize << 32),
        Err(Error::Invalid(_))
    ));
    for (name, addr, count) in [("missing", 0, 1), ("storage", 4, 1), ("storage", 3, 2)] {
        let error = dut.read_memory(name, addr, count).unwrap_err();
        assert_eq!(error.failure().unwrap().code, "invalid");
    }
    let words = dut.read_memory("storage", 0, 4)?;
    assert!(words.iter().all(|word| word.bits() == "xxxxxxxx"));
    assert_eq!((dut.step_count(), dut.cycle()), (0, 0));
    // A first signal observation still settles the design and checks outputs.
    let error = dut.peek("count").unwrap_err();
    let failure = error.failure().unwrap();
    assert_eq!(failure.code, "runtime");
    assert_eq!((failure.step, failure.cycle), (1, 0));
    assert_eq!(sim.replay(&trace)?.failure.as_ref(), Some(failure));
    let text = std::fs::read_to_string(trace)?;
    assert_eq!(text.lines().count(), 4);
    let first = text.lines().nth(1).unwrap();
    assert!(first.contains(r#""op":"memory""#));
    assert!(first.contains(r#""step":0"#));
    Ok(())
}
