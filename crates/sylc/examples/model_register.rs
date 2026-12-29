//! Build with `cargo build -p sylc --example model_register`. Use the executable
//! as a reference for Swap/MixedSwap or an extern binding for MixedSwap.ip.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut q = "x".repeat(8);
    let mut swap = false;
    let mut output = io::stdout().lock();
    for (seq, line) in io::stdin().lock().lines().enumerate() {
        let request: Value = serde_json::from_str(&line?)?;
        if request["version"] != 1 || request["seq"] != seq {
            return Err("expected model v1 with consecutive sequence numbers".into());
        }
        let op = request["op"].as_str().ok_or("missing operation")?;
        let mut outputs = json!({});
        match op {
            "init" if seq == 0 => {
                swap = request["role"] == "reference";
                let name = request["module"]
                    .as_array()
                    .and_then(|m| m.last())
                    .and_then(Value::as_str);
                if !matches!(
                    (swap, name),
                    (true, Some("Swap" | "MixedSwap")) | (false, Some("VendorRegister"))
                ) || request["ports"]["d"]["width"] != 8
                {
                    return Err("expected the byte register example".into());
                }
            }
            "eval" if seq > 0 => {
                if request["clock_changes"]["clk"] == json!({"from":"0","to":"1"}) {
                    let input = &request["inputs"];
                    match (input["rst"].as_str(), input["en"].as_str()) {
                        (Some("1"), _) => q = "0".repeat(8),
                        (Some("0"), Some("0")) => {}
                        (Some("0"), Some("1")) => {
                            let d = input["d"].as_str().ok_or("missing data")?;
                            if d.len() != 8 || !d.is_ascii() {
                                return Err("expected eight bits".into());
                            }
                            // Slice bit strings so unknown values survive unchanged.
                            q = if swap {
                                format!("{}{}", &d[4..], &d[..4])
                            } else {
                                d.into()
                            };
                        }
                        _ => return Err("drive known controls at the rising edge".into()),
                    }
                }
                outputs = json!({"q":q});
            }
            "finish" if seq > 0 => {}
            _ => return Err("expected init, eval, finish".into()),
        }
        writeln!(
            output,
            "{}",
            json!({"version":1,"seq":seq,"outputs":outputs})
        )?;
        output.flush()?;
        if op == "finish" {
            return Ok(());
        }
    }
    Err("unexpected EOF".into())
}
