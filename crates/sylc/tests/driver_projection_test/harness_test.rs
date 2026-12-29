use super::simulation_dir::{SimulationDir, run, tool_available};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fmt::Write, fs, path::Path, process::Command, sync::LazyLock};

const SOURCE: &str = "design_test.syl";
const RTL: &str = "design_test.sv";

static ICARUS: LazyLock<bool> = LazyLock::new(|| {
    let available = tool_available("iverilog") && tool_available("vvp");
    if !available {
        assert!(
            std::env::var_os("SYL_REQUIRE_RTL").is_none(),
            "driver projection checks require iverilog and vvp"
        );
        eprintln!("SKIP driver projection RTL comparison: missing iverilog or vvp");
    }
    available
});

fn sylc(work: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sylc"));
    cmd.current_dir(work)
        .args(["--diagnostics-format", "json"])
        .args(args);
    cmd
}

// Each fixture has one input and one output. The CLI flattens view port
// names for stimulus and SV, but waveforms preserve the view hierarchy.
pub(super) fn verify(
    source: &str,
    (drive, input_width): (&str, usize),
    (observe, output_width): (&str, usize),
    override_n: Option<usize>,
    reference: impl Fn(u64) -> u64,
) {
    let dir = SimulationDir::new("projection");
    let work = &dir.0;
    fs::write(work.join(SOURCE), source).unwrap();
    run(&mut sylc(work, &["check", SOURCE]), source);
    run(
        &mut sylc(work, &["emit", SOURCE, "--top", "Top", "--out", RTL]),
        source,
    );
    let input = drive.replace('.', "_");
    let output = observe.replace('.', "_");
    let mut stimulus = Vec::new();
    let mut changes = Vec::new();
    let mut expected = Vec::new();
    let mut statements = String::new();
    for (step, value) in inputs(input_width).into_iter().enumerate() {
        let bits = reference(value);
        assert!(bits < (1 << output_width));
        stimulus.push(json!({"drive":{(&input):value}, "expect":{(&output):bits}}));
        let word = format!("{bits:0output_width$b}");
        if expected.last() != Some(&word) {
            changes.push(json!({"time":step.to_string(), "value":word}));
        }
        expected.push(word);
        writeln!(
            statements,
            "data = {input_width}'d{value}; #1; $display(\"%b\", result);"
        )
        .unwrap();
    }
    fs::write(
        work.join("stimulus_test.json"),
        serde_json::to_vec(&stimulus).unwrap(),
    )
    .unwrap();
    let mut sim = sylc(
        work,
        &[
            "sim",
            SOURCE,
            "--top",
            "Top",
            "--stimulus",
            "stimulus_test.json",
            "--vcd",
            "result_test.vcd",
            "--fail-on-x",
        ],
    );
    if let Some(n) = override_n {
        sim.args(["--param", &format!("N={n}")]);
    }
    let native = run(&mut sim, source);
    let last = format!("{output}={}", expected.last().unwrap());
    assert!(
        String::from_utf8(native.stdout)
            .unwrap()
            .lines()
            .any(|line| line == last),
        "{source}"
    );

    // Independently check every settled value, including exact width and
    // leading zeroes. An empty or truncated simulation must fail too.
    let wave = run(
        &mut sylc(
            work,
            &[
                "trace",
                "--vcd",
                "result_test.vcd",
                "--signal",
                &format!("Top.{observe}"),
                "--changes",
                "--json",
            ],
        ),
        source,
    );
    let trace: Value = serde_json::from_slice(&wave.stdout).unwrap();
    assert_eq!(trace["schema_version"], 1);
    assert_eq!(
        trace["vcd"]["end"],
        (stimulus.len() - 1).to_string(),
        "{source}"
    );
    assert_eq!(trace["signals"][0]["width"], output_width, "{source}");
    assert_eq!(trace["signals"][0]["changes"], json!(changes), "{source}");

    if !*ICARUS {
        return;
    }
    let parameter = override_n.map_or_else(String::new, |n| format!("#(.N({n}))"));
    let bench = format!(
        r#"module bench;
            reg [{input_width}-1:0] data;
            wire [{output_width}-1:0] result;
            Top {parameter} dut(.{input}(data), .{output}(result));
            initial begin
                if ($bits(dut.{input}) != {input_width} || $bits(dut.{output}) != {output_width})
                    $fatal(1, "DUT port width mismatch");
                {statements}
            end
        endmodule"#
    );
    fs::write(work.join("bench_test.sv"), bench).unwrap();
    run(
        Command::new("iverilog").current_dir(work).args([
            "-g2012",
            "-s",
            "bench",
            "-o",
            "rtl",
            RTL,
            "bench_test.sv",
        ]),
        source,
    );
    let rtl = run(Command::new("vvp").current_dir(work).arg("rtl"), source);
    let actual = String::from_utf8(rtl.stdout).unwrap();
    assert_eq!(actual.lines().collect::<Vec<_>>(), expected, "{source}");
}

fn inputs(width: usize) -> Vec<u64> {
    if width <= 8 {
        return (0..1 << width).collect();
    }
    // Walk a single one and a single zero through every lane.
    let mask = (1 << width) - 1;
    let mut values = vec![0, mask];
    for i in 0..width {
        values.extend([1 << i, mask ^ (1 << i)]);
    }
    values
}

pub(super) fn reject(source: &str, codes: &[&str]) -> Vec<Value> {
    let dir = SimulationDir::new("invalid_projection");
    fs::write(dir.0.join(SOURCE), source).unwrap();
    let mut first = None;
    for args in [
        &["check", SOURCE][..],
        &["emit", SOURCE, "--top", "Top", "--out", RTL],
        &["sim", SOURCE, "--top", "Top", "--cycles", "0"],
    ] {
        let output = sylc(&dir.0, args).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}\n{source}\n{output:?}"
        );
        assert!(output.stdout.is_empty(), "{args:?}\n{source}");
        assert!(
            !dir.0.join(RTL).exists(),
            "emitted invalid circuit\n{source}"
        );
        let report: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(report["schema_version"], 1);
        let diagnostics = report["diagnostics"].as_array().unwrap();
        for diagnostic in diagnostics {
            assert_eq!(diagnostic["severity"], "error", "{diagnostic}");
            assert_eq!(diagnostic["location"]["file"], SOURCE, "{diagnostic}");
        }
        let actual: BTreeSet<_> = diagnostics
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert_eq!(
            actual,
            codes.iter().copied().collect(),
            "{args:?}\n{source}\n{report}"
        );
        if let Some(previous) = &first {
            assert_eq!(previous, diagnostics, "{args:?}\n{source}");
        } else {
            first = Some(diagnostics.clone());
        }
    }
    first.unwrap()
}
