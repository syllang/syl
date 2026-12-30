//! Record or verify one portable CheckedSkid interaction from the Syl repository root.
use std::{env, error::Error, path::PathBuf};
use syltest::{Design, Step};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let action = args
        .next()
        .ok_or("expected record, record-failure or verify")?;
    let path = PathBuf::from(args.next().ok_or("expected a trace path")?);
    if args.next().is_some() {
        return Err("expected only an action and a trace path".into());
    }
    let design = Design::new("examples/formal/checked_skid.syl", "CheckedSkid");
    if action == "verify" {
        let report = design.simulator().replay(&path)?;
        println!(
            "verified {} steps and {} committed cycles",
            report.steps, report.cycle
        );
        if let Some(failure) = report.failure {
            println!("reproduced {failure}");
        }
        return Ok(());
    }
    if action != "record" && action != "record-failure" {
        return Err("expected record, record-failure or verify".into());
    }

    let mut dut = design.simulator().record(&path).open()?;
    dut.reset()?;
    dut.apply(
        Step::new()
            .drive("up_valid", true)
            .drive("up_payload", 17)
            .drive("down_ready", false)
            .clock("clk"),
    )?;
    if dut.peek("up_ready")?.as_bool()? {
        dut.apply(Step::new().drive("up_payload", 34).clock("clk"))?;
    }
    let words = dut.peek_many(["buffered.head", "buffered.tail"])?;
    println!(
        "head={} tail={}",
        words.get("buffered.head")?,
        words.get("buffered.tail")?
    );
    dut.expect("buffered.full", true)?;
    if action == "record-failure" {
        match dut.expect("buffered.head", 34) {
            Err(err) if err.failure().is_some_and(|f| f.code == "mismatch") => {
                println!("recorded the intentional mismatch: {err}");
            }
            Err(err) => return Err(err.into()),
            Ok(()) => return Err("expected the wrong head value to fail".into()),
        }
    } else {
        dut.expect("buffered.head", 17)?;
    }
    dut.close()?;
    println!("recorded {}", path.display());
    Ok(())
}
