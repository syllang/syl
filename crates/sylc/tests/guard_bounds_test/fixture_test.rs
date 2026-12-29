use super::simulation_dir::{SimulationDir, run, tool_available};
use serde_json::{Value, json};
use std::{env, fs, process::Command, sync::LazyLock};

const OUT_OF_BOUNDS: &str = "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS";
const UNRESOLVED: &str = "E_MIDDLE_BOUNDS_UNRESOLVED";

static RTL: LazyLock<bool> = LazyLock::new(|| {
    let installed = tool_available("iverilog") && tool_available("vvp");
    assert!(
        installed || env::var_os("SYL_REQUIRE_RTL").is_none(),
        "Icarus and vvp are required"
    );
    installed
});

pub(super) struct Design {
    work: SimulationDir,
    source: String,
}

impl Design {
    pub(super) fn new(source: String) -> Self {
        let work = SimulationDir::new("guard_bounds");
        fs::write(work.0.join("guard_test.syl"), &source).unwrap();
        Self { work, source }
    }

    fn command(&self, binary: &str) -> Command {
        let mut command = Command::new(binary);
        command.current_dir(&self.work.0);
        command
    }

    fn sylc(&self, command: &str) -> Command {
        let mut cmd = self.command(env!("CARGO_BIN_EXE_sylc"));
        cmd.args([command, "guard_test.syl", "--no-std"]);
        cmd
    }

    pub(super) fn check(&self) {
        run(&mut self.sylc("check"), &self.source);
    }

    pub(super) fn emit(&self, top: &str) {
        run(
            self.sylc("emit")
                .args(["--top", top, "--out", "guard_test.sv"]),
            &self.source,
        );
        assert!(self.work.0.join("guard_test.sv").metadata().unwrap().len() > 0);
    }

    pub(super) fn reject(&self) {
        self.reject_at(&["place Drive"], &[]);
    }

    pub(super) fn reject_at(&self, sites: &[&str], bindings: &[&str]) {
        let details = self.check_failure(&[OUT_OF_BOUNDS], sites);
        for detail in ["idx(q,7)", "K=2", "Top."].iter().chain(bindings) {
            assert!(details.contains(detail), "missing {detail} in {details}");
        }
    }

    pub(super) fn block_unproved_access(&self, site: &str) {
        // A stronger analysis can legitimately find a precise witness.
        self.check_failure(&[UNRESOLVED, OUT_OF_BOUNDS], &[site]);
    }

    fn check_failure(&self, codes: &[&str], sites: &[&str]) -> String {
        let mut checked = None;
        for command in ["check", "emit"] {
            let mut cmd = self.sylc(command);
            if command == "emit" {
                cmd.args(["--top", "Top", "--out", "guard_test.sv"]);
            }
            let out = cmd.args(["--diagnostics-format", "json"]).output().unwrap();
            assert_eq!(
                out.status.code(),
                Some(1),
                "{cmd:?}\n{}\n{}",
                self.source,
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(out.stdout.is_empty());
            assert!(!self.work.0.join("guard_test.sv").exists());
            let report: Value = serde_json::from_slice(&out.stderr).unwrap();
            let errors = report["diagnostics"].as_array().unwrap();
            assert_eq!(errors.len(), 1, "{}\n{report}", self.source);
            let error = &errors[0];
            assert_eq!(error["severity"], "error");
            assert!(
                codes.contains(&error["code"].as_str().unwrap()),
                "{}\n{report}",
                self.source
            );
            if let Some(expected) = &checked {
                assert_eq!(expected, error, "check and emit disagree");
            } else {
                checked = Some(error.clone());
            }
        }
        let error = checked.unwrap();
        let mut snippets = Vec::new();
        let mut details = Vec::new();
        for item in std::iter::once(&error).chain(error["related"].as_array().unwrap()) {
            let loc = &item["location"];
            assert_eq!(loc["file"], "guard_test.syl");
            let start = loc["byte_start"].as_u64().unwrap() as usize;
            let end = loc["byte_end"].as_u64().unwrap() as usize;
            snippets.push(&self.source[start..end]);
            details.push(item["message"].as_str().unwrap());
        }
        for site in ["q[7]"].iter().chain(sites) {
            assert!(
                snippets.iter().any(|s| s.contains(site)),
                "missing {site} in {error}"
            );
        }
        details.join("\n")
    }

    pub(super) fn simulate(&self, top: &str, params: &[&str], width: usize, active: bool) {
        let stimulus = [0, 1].map(|d| {
            let high = if active { d.to_string() } else { "z".into() };
            let q = high + &"z".repeat(width - 1);
            json!({"drive": {"d": d}, "expect": {"q": q}})
        });
        fs::write(
            self.work.0.join("input_test.json"),
            serde_json::to_vec(&stimulus).unwrap(),
        )
        .unwrap();
        run(
            self.sylc("sim")
                .args(["--top", top, "--stimulus", "input_test.json"])
                .args(params),
            &self.source,
        );
    }

    pub(super) fn elaborate_narrow_bus(&self, count: u64, active: bool) {
        if *RTL {
            let mut cmd = self.command("iverilog");
            cmd.args([
                "-g2012",
                "-tnull",
                "-s",
                "Drive",
                "-PDrive.K=2",
                &format!("-PDrive.C={count}"),
                "guard_test.sv",
            ]);
            let out = cmd.output().unwrap();
            let stderr = String::from_utf8(out.stderr).unwrap();
            assert_eq!(
                out.status.success(),
                !active,
                "{cmd:?}\n{}\n{stderr}",
                self.source
            );
            if active {
                assert!(
                    stderr.contains("q[7]") && stderr.contains("out of range"),
                    "{stderr}"
                );
            }
        }
    }

    pub(super) fn verify_bus(&self, active: bool) {
        self.check();
        self.emit("Top");
        self.simulate("Top", &[], 4, active);
        if *RTL {
            fs::write(
                self.work.0.join("bench_test.sv"),
                r#"module bench #(parameter DRIVE = 0);
    wire [3:0] q;
    reg d;
    Top dut(.*);
    initial begin
        for (int i = 0; i < 2; ++i) begin
            d = i[0];
            #1;
            if (q !== (DRIVE ? {d, 3'bzzz} : 4'bzzzz)) $fatal(1, "unexpected drive %b", q);
        end
        $finish;
    end
endmodule
"#,
            )
            .unwrap();
            run(
                self.command("iverilog").args([
                    "-g2012",
                    "-s",
                    "bench",
                    if active {
                        "-Pbench.DRIVE=1"
                    } else {
                        "-Pbench.DRIVE=0"
                    },
                    "-o",
                    "rtl",
                    "guard_test.sv",
                    "bench_test.sv",
                ]),
                &self.source,
            );
            run(self.command("vvp").arg("rtl"), &self.source);
        }
    }
}
