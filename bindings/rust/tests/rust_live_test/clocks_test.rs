use super::{root, skid};
use syltest::{Design, Error, Polarity, Result, Step};
use tempfile::tempdir;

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
