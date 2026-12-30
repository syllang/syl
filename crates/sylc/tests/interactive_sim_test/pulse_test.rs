//! The stimulus file and the live stream must execute the same hardware.
use super::{CDC, PIPELINE, run_in};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn compare(source: &str, top: &str, steps: Value, read: &[&str], options: &[&str]) -> Value {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    fs::write(dir.join("dut_test.syl"), source).unwrap();
    fs::write(dir.join("steps_test.json"), steps.to_string()).unwrap();
    let offline = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(dir)
        .args([
            "sim",
            "dut_test.syl",
            "--top",
            top,
            "--diagnostics-format=json",
            "--stimulus",
            "steps_test.json",
        ])
        .args(options)
        .output()
        .unwrap();
    let stdout = String::from_utf8(offline.stdout).unwrap();
    let stderr = String::from_utf8(offline.stderr).unwrap();
    let success = offline.status.success();

    let mut requests = String::new();
    for mut fields in steps.as_array().unwrap().iter().cloned() {
        fields["op"] = "step".into();
        fields["read"] = json!(read);
        requests.push_str(&fields.to_string());
        requests.push('\n');
    }
    let replies = run_in(dir, top, options, &requests, success);
    let last = replies.last().unwrap();
    let logs = replies
        .iter()
        .filter_map(|r| r["logs"].as_array())
        .flatten()
        .map(|line| format!("{}\n", line.as_str().unwrap()))
        .collect::<String>();
    if success {
        let mut expected = format!("{logs}{top} cycles={}\n", last["cycle"]);
        for name in read {
            expected.push_str(&format!(
                "{name}={}\n",
                last["values"][name].as_str().unwrap()
            ));
        }
        assert_eq!(stdout, expected);
    } else {
        assert_eq!(stdout, logs);
        let report: Value = serde_json::from_str(&stderr).unwrap();
        let diagnostic = &report["diagnostics"][0];
        let error = &last["error"];
        // Offline diagnostics also include a step and top or cycle prefix.
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .ends_with(error["message"].as_str().unwrap()),
            "{diagnostic}\n{error}"
        );
        assert_eq!(
            diagnostic["location"]["start_line"],
            error["location"]["line"]
        );
        assert_eq!(
            diagnostic["location"]["byte_start"],
            error["location"]["byte_start"]
        );
    }
    last.clone()
}

#[test]
fn both_modes_sample_simultaneous_edges_and_clock_free_steps() {
    let last = compare(
        CDC,
        "PulseSynchronizer",
        json!([
            {"drive":{"src_rst":"1","dst_rst":"1","src_pulse":"0"},"clocks":["src_clk","dst_clk"]},
            {"drive":{"src_rst":"0","dst_rst":"0","src_pulse":"1"},"clocks":["dst_clk","src_clk"]},
            {},
            {"clocks":["dst_clk"],"expect":{"dst_pulse":"0"}},
            {"clocks":["dst_clk"],"expect":{"dst_pulse":"1"}}
        ]),
        &["dst_pulse"],
        &[],
    );
    assert_eq!(last["ok"], true);
    assert_eq!(last["cycle"], 4);
    let last = compare(
        PIPELINE,
        "Top",
        json!([
            {"drive":{"rst":"0"},"expect":{"y":"0"}},
            {"drive":{"rst":"1","i":"11"},"clocks":["clk"],"expect":{"y":"11"}},
            {"drive":{"i":"x1z0"},"clocks":["clk"],"expect":{"y":"x1z0"}}
        ]),
        &["y"],
        &[],
    );
    assert_eq!(last["values"]["y"], "x1z0");
}

#[test]
fn both_modes_choose_the_same_first_failure() {
    let strict = &["--fail-on-x"];
    for (sample, code) in [
        (json!({}), "runtime"),
        (json!({"expect":{"y":"0"}}), "mismatch"),
    ] {
        let last = compare(PIPELINE, "Top", json!([sample]), &[], strict);
        assert_eq!(last["error"]["code"], code);
    }
    let last = compare(
        r#"cell Top(clk:in Clock,i:in Bit)->y:Bit {
            log("sample {i:b}")
            assert(i)
            y:=i
        }"#,
        "Top",
        json!([
            {"drive":{"i":"1"},"clocks":["clk"]},
            {"drive":{"i":"0"},"clocks":["clk"],"expect":{"y":"1"}}
        ]),
        &[],
        strict,
    );
    assert_eq!(last["error"]["code"], "assertion");
    assert_eq!(last["error"]["phase"], "rising");
    assert_eq!(last["cycle"], 1);
}
