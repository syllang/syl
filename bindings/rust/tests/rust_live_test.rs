//! Exercise the real interactive CLI. Enable live-tests and set SYLC.
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Command,
};
use syltest::{Design, Direction, Error, Polarity, Result, Step};
use tempfile::tempdir;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn skid() -> Design {
    Design::new("examples/formal/checked_skid.syl", "CheckedSkid").cwd(root())
}

#[test]
fn nested_signals_do_not_need_debug_ports() -> Result<()> {
    let mut dut = skid().sim()?;
    assert_eq!(dut.top(), "CheckedSkid");
    assert!(
        dut.ports()
            .iter()
            .any(|p| { p.name == "down_payload" && p.width == 8 && p.direction == Direction::Out })
    );
    assert_eq!(
        dut.describe("buffered.head")?.path,
        "CheckedSkid.buffered.head"
    );
    assert_eq!(dut.step_count(), 0);
    assert_eq!(dut.peek("buffered.head")?.bits(), "xxxxxxxx");
    let first_step = dut.step_count();
    assert_eq!(dut.peek("buffered.head")?.bits(), "xxxxxxxx");
    assert_eq!(dut.step_count(), first_step);

    dut.reset()?;
    dut.apply(
        Step::new()
            .drive("up_valid", true)
            .drive("up_payload", 17)
            .drive("down_ready", false)
            .clock("clk")
            .expect("buffered.head", 17),
    )?;
    dut.poke("up_payload", 34)?;
    let before = dut.peek_many(["buffered.head", "buffered.full", "buffered.push"])?;
    assert_eq!(before.get("buffered.head")?.as_u64()?, 17);
    assert!(before.get("buffered.push")?.as_bool()?);
    assert!(!before.get("buffered.full")?.as_bool()?);
    let after = dut.apply(
        Step::new()
            .clock("clk")
            .read("buffered.head")
            .read("CheckedSkid.buffered.tail")
            .expect("buffered.full", 1)
            .expect("buffered.push", 0)
            .expect("down_payload", 17),
    )?;
    assert_eq!(after.get("buffered.head")?.bits(), "00010001");
    assert_eq!(after.get("CheckedSkid.buffered.tail")?.as_u64()?, 34);
    assert_eq!(dut.cycle(), 3);
    assert!(dut.peek("buffered.$local.valid")?.as_bool()?);
    dut.close()
}

#[test]
fn adaptive_stalls_match_a_queue_model() -> Result<()> {
    let mut dut = skid().sim()?;
    dut.reset()?;
    let mut reference = VecDeque::<u64>::new();
    let mut random = 0x7e57_u64;
    let mut sent = 0;
    let mut received = 0;
    let mut held = None;
    for _ in 0..256 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let ready = random & 16 != 0;
        if held.is_none() && random & 256 != 0 {
            held = Some((random >> 10) & 255);
        }
        let sample = dut.apply(
            Step::new()
                .drive("up_valid", held.is_some())
                .drive("up_payload", held.unwrap_or(0))
                .drive("down_ready", ready)
                .read("up_ready")
                .read("down_valid")
                .read("down_payload")
                .read("buffered.full"),
        )?;
        let can_send = sample.get("up_ready")?.as_bool()?;
        assert_eq!(can_send, reference.len() < 2);
        assert_eq!(
            sample.get("buffered.full")?.as_bool()?,
            reference.len() == 2
        );
        assert_eq!(sample.get("down_valid")?.as_bool()?, !reference.is_empty());
        if let Some(expected) = reference.front() {
            assert_eq!(sample.get("down_payload")?.as_u64()?, *expected);
            if ready {
                reference.pop_front();
                received += 1;
            }
        }
        if can_send && let Some(word) = held.take() {
            reference.push_back(word);
            sent += 1;
        }
        dut.step()?;
    }
    assert!(received > 40);
    assert_eq!(sent, received + reference.len());
    Ok(())
}

#[test]
fn invalid_steps_are_atomic_and_do_not_poison_the_session() -> Result<()> {
    let mut dut = skid().sim()?;
    dut.reset()?;
    dut.poke("up_payload", 17)?;
    let before = (dut.step_count(), dut.cycle());
    for request in [
        Step::new().drive("up_payload", 34).clock("clk").read("bad"),
        Step::new().drive("up_payload", 256),
        Step::new().drive("up_payload", "z"),
        Step::new().drive("buffered.head", 0),
        Step::new().drive("down_valid", 0),
        Step::new().drive("clk", 1),
        Step::new().clocks(["clk", "clk"]),
        Step::new()
            .expect("buffered.head", 0)
            .expect("CheckedSkid.buffered.head", 0),
    ] {
        let err = dut.apply(request).unwrap_err();
        let failure = err.failure().unwrap();
        assert_eq!(failure.code, "invalid");
        assert!(!failure.terminal);
        assert_eq!((dut.step_count(), dut.cycle()), before);
        assert_eq!(dut.peek("up_payload")?.as_u64()?, 17);
    }
    assert!(dut.poke("up_payload", -1).is_err());
    assert!(
        dut.apply(Step::new().drive("up_payload", 2).drive("up_payload", 2))
            .is_err()
    );
    assert_eq!((dut.step_count(), dut.cycle()), before);
    dut.close()
}

#[test]
fn exact_four_state_values_can_exceed_machine_words() -> Result<()> {
    let tmp = tempdir()?;
    let file = tmp.path().join("wide_test.syl");
    std::fs::write(
        &file,
        "cell Wide(a: in UInt<257>, y: out UInt<257>) { y := a }\n",
    )?;
    let mut dut = Design::new(file, "Wide").sim()?;
    assert_eq!(dut.describe("a")?.width, 257);
    let bits = format!("10xz{}", "1".repeat(253));
    dut.poke("a", &bits)?;
    dut.expect("y", &bits)?;
    let y = dut.peek("y")?;
    assert_eq!(y.bits(), bits);
    assert!(matches!(y.as_u64(), Err(Error::Unknown(_))));
    let known = format!("1{}", "0".repeat(256));
    dut.poke("a", &known)?;
    assert_eq!(dut.peek("y")?.bits(), known);
    assert!(matches!(
        dut.peek("y")?.as_u128(),
        Err(Error::Overflow(128))
    ));
    assert!(dut.step().is_err());
    Ok(())
}

#[test]
fn active_low_reset_bounded_wait_and_repeat() -> Result<()> {
    let mut dut = Design::new("examples/std/cdc.syl", "Sync2FFAsyncLow")
        .cwd(root())
        .sim()?;
    assert!(dut.ports().iter().any(|p| p.reset == Some(Polarity::Low)));
    dut.poke("async_in", 1)?;
    dut.reset_cycles(3)?;
    assert_eq!(dut.cycle(), 3);
    dut.expect("dst_rst_n", 1)?;
    assert_eq!(dut.wait_until(2, |d| d.peek("sync_out")?.as_bool())?, 2);
    assert_eq!(dut.wait_until(0, |d| d.peek("sync_out")?.as_bool())?, 0);
    let err = dut.wait_until(4, |_| Ok(false)).unwrap_err();
    assert!(matches!(err, Error::Wait { steps: 4, cycle: 9 }));
    dut.steps(1000)?;
    assert_eq!(dut.cycle(), 1009);
    dut.expect("sync_out", true)?;
    Ok(())
}

#[test]
fn grouped_clocks_commit_together_and_do_not_infer_another_domain() -> Result<()> {
    let mut dut = Design::new("examples/std/cdc.syl", "PulseSynchronizer")
        .cwd(root())
        .sim()?;
    assert!(dut.step().is_err());
    assert!(dut.reset().is_err());
    assert!(dut.step_on(std::iter::empty::<String>()).is_err());
    assert_eq!(dut.step_count(), 0);
    let both = ["src_clk", "dst_clk"];
    dut.apply(
        Step::new()
            .drive("src_pulse", 0)
            .drive("src_rst", 1)
            .drive("dst_rst", 1)
            .clocks(both)
            .expect("dst_pulse", 0),
    )?;
    dut.apply(
        Step::new()
            .drive("src_pulse", 1)
            .drive("src_rst", 0)
            .drive("dst_rst", 0)
            .clocks(both)
            .expect("dst_pulse", 0),
    )?;
    assert_eq!(dut.cycle(), 2);
    dut.step_on(["dst_clk"])?;
    dut.expect("dst_pulse", 0)?;
    let elapsed = dut.wait_until_on(["dst_clk"], 4, |d| d.peek("dst_pulse")?.as_bool())?;
    assert_eq!(elapsed, 1);
    assert_eq!(dut.cycle(), 4);
    // The source pulse lasted one source edge. Return it low before resuming that clock.
    dut.poke("src_pulse", 0)?;
    dut.steps_on(both, 3)?;
    dut.expect("dst_pulse", 0)?;
    dut.reset_on("dst_rst", ["dst_clk"], 1)?;
    assert_eq!(dut.cycle(), 8);
    dut.expect("dst_pulse", 0)?;
    Ok(())
}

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
fn saved_instance_selects_the_bound_width() -> Result<()> {
    let tmp = tempdir()?;
    let instance = tmp.path().join("wide.json");
    let source = "examples/std/skid.syl";
    let output = Command::new(std::env::var_os("SYLC").unwrap_or_else(|| "sylc".into()))
        .current_dir(root())
        .args([
            "instance",
            source,
            "--top",
            "SkidBuffer",
            "--param",
            "T_WIDTH=65",
            "--out",
        ])
        .arg(&instance)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut dut = Design::from_instance(source, instance).cwd(root()).sim()?;
    let value = 1_u128 << 64;
    dut.reset()?;
    dut.apply(
        Step::new()
            .drive("up_payload", value)
            .drive("up_valid", true)
            .drive("down_ready", false)
            .clock("clk")
            .expect("head", value),
    )?;
    assert_eq!(dut.peek("down_payload")?.as_u128()?, value);
    Ok(())
}

#[test]
fn compiler_diagnostics_survive_a_failed_launch() {
    let err = match Design::new("examples/formal/checked_skid.syl", "NonexistentTop")
        .cwd(root())
        .sim()
    {
        Err(e) => e,
        Ok(_) => panic!("invalid target was accepted"),
    };
    assert!(err.to_string().contains("NonexistentTop"), "{err}");
}

#[test]
fn signal_discovery_walks_every_page_without_advancing() -> Result<()> {
    let mut dut = Design::new("examples/rv32/soc_pins.syl", "Rv32Pins")
        .cwd(root())
        .resource("firmware.hex", "examples/onboarding/firmware.hex")
        .sim()?;
    let all = dut.signals("")?;
    assert!(all.len() > 256);
    let prefix = "Rv32Soc_0.Rv32Core_0.";
    let cpu = dut.signals(prefix)?;
    let canonical = format!("Rv32Pins.{prefix}");
    let expected: Vec<_> = all
        .into_iter()
        .filter(|s| s.path.starts_with(&canonical))
        .collect();
    assert_eq!(cpu, expected);
    assert!(cpu.contains(&dut.describe("Rv32Soc_0.Rv32Core_0.Rv32Fetch_0.pc")?));
    assert_eq!(dut.step_count(), 0);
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
fn dut_messages_are_separate_from_responses_and_bounded() -> Result<()> {
    let tmp = tempdir()?;
    let file = tmp.path().join("log_test.syl");
    std::fs::write(&file, "cell Echo(clk: in Clock) { log(\"sampled\") }\n")?;
    let mut dut = Design::new(&file, "Echo").sim()?;
    dut.steps(200)?;
    assert_eq!(dut.logs().len(), 128);
    assert!(dut.logs().iter().all(|line| line.contains("sampled")));
    assert!(dut.logs_truncated());
    dut.step()?;
    assert_eq!(dut.logs().len(), 1);
    assert!(!dut.logs_truncated());
    dut.close()
}

#[test]
fn unique_warnings_are_scoped_to_a_step_and_survive_replay() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("warnings.jsonl");
    let file = tmp.path().join("unique_test.syl");
    std::fs::write(
        &file,
        "cell Top(clk: in Clock, i: in Bit) -> y: Bit {\n y := select unique { i=>1, i=>0, default=>0, }\n}\n",
    )?;
    let design = Design::new(&file, "Top");
    let mut dut = design.simulator().record(&trace).open()?;
    dut.poke("i", 1)?;
    assert!(dut.peek("y")?.as_bool()?);
    assert_eq!(dut.warnings().len(), 1);
    let warning = &dut.warnings()[0];
    assert_eq!(warning.code, "W_SIM_UNIQUE");
    assert_eq!(warning.path, "Top.y");
    assert_eq!(warning.cycle, 0);
    assert_eq!(
        warning.location.as_ref().unwrap()["uri"],
        "syl-module:///unique_test.syl"
    );
    assert!(!dut.warnings_truncated());
    dut.steps(70)?;
    assert_eq!(dut.warnings().len(), 64);
    assert!(dut.warnings_truncated());
    dut.poke("i", 0)?;
    assert!(dut.warnings().is_empty());
    assert!(!dut.warnings_truncated());
    dut.close()?;
    let original = std::fs::read_to_string(&trace)?;
    assert!(original.contains("W_SIM_UNIQUE"));
    assert!(design.simulator().replay(&trace)?.failure.is_none());
    let mut strict = design.simulator().strict_unique().open()?;
    let error = strict.poke("i", 1).unwrap_err();
    assert_eq!(error.failure().unwrap().code, "runtime");
    assert!(!strict.is_open());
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

#[test]
fn clock_free_active_low_reset_is_released_and_replayable() -> Result<()> {
    let tmp = tempdir()?;
    let trace = tmp.path().join("reset.jsonl");
    let design = Design::new("examples/std/cdc.syl", "Sync2FFAsyncLow").cwd(root());
    let mut dut = design.simulator().record(&trace).open()?;
    assert!(dut.steps(0).is_err());
    assert!(dut.reset_on("dst_rst_n", ["dst_clk"], 0).is_err());
    assert!(dut.reset_on("dst_rst_n", Vec::<&str>::new(), 1).is_err());
    assert_eq!(dut.step_count(), 0);
    dut.reset_cycles(0)?;
    assert_eq!((dut.step_count(), dut.cycle()), (2, 0));
    assert!(dut.peek("dst_rst_n")?.as_bool()?);
    assert!(!dut.peek("sync_out")?.as_bool()?);
    dut.poke("async_in", 1)?;
    dut.steps(2)?;
    assert!(dut.peek("sync_out")?.as_bool()?);
    dut.reset_on("dst_rst_n", Vec::<&str>::new(), 0)?;
    assert_eq!(dut.cycle(), 2);
    assert!(!dut.peek("sync_out")?.as_bool()?);
    dut.close()?;
    let replay = design.simulator().replay(&trace)?;
    assert_eq!((replay.steps, replay.cycle), (7, 2));
    Ok(())
}

#[test]
fn zero_pulses_need_no_unique_clock_and_leave_synchronous_state_unchanged() -> Result<()> {
    let tmp = tempdir()?;
    let file = tmp.path().join("dual_test.syl");
    std::fs::write(
        &file,
        r#"
cell Other<B: Domain>(clk: in Clock<B>) -> y: Bit {
    reg second: Bit
    next second := 1
    y := second
}
cell Dual<A: Domain, B: Domain>(
    a: in Clock<A>, b: in Clock<B>, rst_n: in Reset<A, Async, ActiveLow>,
    x: out Bit, y: out Bit,
) {
    reg first: Bit reset(rst_n, 0)
    next first := 1
    x := first
    let other = place Other<B>(clk: b)
    y := other
}
"#,
    )?;
    let mut dual = Design::new(file, "Dual").sim()?;
    assert!(dual.reset().is_err());
    dual.reset_cycles(0)?;
    assert_eq!((dual.step_count(), dual.cycle()), (2, 0));
    assert!(!dual.peek("x")?.as_bool()?);
    assert_eq!(dual.peek("y")?.bits(), "x");
    let mut sync = skid().sim()?;
    sync.reset_cycles(0)?;
    assert!(!sync.peek("rst")?.as_bool()?);
    assert_eq!(sync.peek("buffered.head")?.bits(), "xxxxxxxx");
    sync.reset()?;
    assert_eq!(sync.peek("buffered.head")?.as_u64()?, 0);
    Ok(())
}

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
