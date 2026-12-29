//! Exercise the real interactive CLI. Enable live-tests and set SYLC.

#[path = "rust_live_test/clocks_test.rs"]
mod clocks;
#[path = "rust_live_test/inputs_test.rs"]
mod inputs;
#[path = "rust_live_test/memory_test.rs"]
mod memory;
#[path = "rust_live_test/recording_test.rs"]
mod recording;

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Command,
};
use syltest::{Design, Direction, Error, Result, Step};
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
