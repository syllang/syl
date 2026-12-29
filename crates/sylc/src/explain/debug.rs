//! Reproduce the diagnostic entirely offline. No solver or waveform viewer
//! is needed for these examples.
use super::{Example, Explanation, Fixture, catalog::source};

const GUARD: &str = "cell Guard(clk: in Clock, d: in Bit) { assert(d) }\n";
// Captured from `sylc prove top.syl --top Guard --bmc --depth 2`. Every
// reproduction checks the original first failure including its byte range.
const WITNESS: &str = r#"{
  "schema_version":1, "top":"Guard", "parameters":{},
  "environment":{"clock":"clk","synchronous_reset":null,"hold_valid_and_payload_after_stall":[]},
  "expected":{"cycle":1,"path":"Guard.assert[0]","message":"assert failed",
              "module":"top.Guard","byte_start":39,"byte_end":48},
  "witness":{
    "format":"Yosys Witness Trace","generator":"smtbmc",
    "clocks":[{"path":["\\clk"],"edge":"posedge","offset":0}],
    "signals":[{"path":["\\clk"],"width":1,"offset":0,"init_only":false},
               {"path":["\\d"],"width":1,"offset":0,"init_only":false}],
    "steps":[{"bits":"00"},{"bits":"00"}]
  }
}"#;

const REPLAY: &[&str] = &[
    "replay",
    "--no-std",
    "top.syl",
    "--top",
    "Guard",
    "--witness",
    "counterexample.json",
    "--json",
];

const fn replay(before: &'static str) -> Example {
    Example {
        args: REPLAY,
        supporting_file: Some(Fixture {
            file: "counterexample.json",
            contents: WITNESS,
        }),
        ..source(before, GUARD)
    }
}

macro_rules! wave {
    ($sample:literal) => {
        concat!(
            "$timescale 1ns $end\n",
            "$scope module Top $end\n",
            "$var wire 1 ! y $end\n",
            "$upscope $end\n",
            "$enddefinitions $end\n",
            "#0 ",
            $sample,
            "\n"
        )
    };
}

pub(super) static ENTRIES: &[Explanation] = &[
    Explanation {
        code: "E_FORMAL",
        summary: "The selected hardware or formal setup is invalid.",
        suggestion: "Check the top, parameters, clock and reset policy. A proof needs an instantiated assertion. Cover needs an explicit goal. This replay needs the original Guard top, and succeeds when it reproduces its failing assertion.",
        example: replay("cell Gate(clk: in Clock, d: in Bit) { assert(d) }\n"),
    },
    Explanation {
        code: "E_REPLAY_INPUT",
        summary: "Native replay could not read or apply the case or formal witness.",
        suggestion: "Use replay --case with a complete file from test --case-out. Use replay --witness with counterexample.json from a failed formal job and the original top, parameters and clock environment. A stimulus array belongs to sim --stimulus.",
        example: Example {
            args: REPLAY,
            file: "counterexample.json",
            supporting_file: Some(Fixture {
                file: "top.syl",
                contents: GUARD,
            }),
            ..source(r#"[{"drive":{"d":"0"},"clocks":["clk"]}]"#, WITNESS)
        },
    },
    Explanation {
        code: "E_REPLAY_MISMATCH",
        summary: "Native replay could not reproduce the recorded first failure.",
        suggestion: "Check the source revision, parameters, firmware, sample phase and first failure in replay --json. For a case, use --compare-source to test an edit. For plan_only, rerun the saved plan_json with its seed. Here a comment shifts the witness source range.",
        example: replay("// New revision\ncell Guard(clk: in Clock, d: in Bit) { assert(d) }\n"),
    },
    Explanation {
        code: "E_INSPECT_SIGNAL",
        summary: "The selected signal ID is unavailable in this specialization.",
        suggestion: "Run inspect --json without --signal and select an ID from the returned hierarchy. Check the top and parameters. This example restores a port that should be named y.",
        example: Example {
            args: &[
                "inspect", "--no-std", "top.syl", "--top", "Top", "--signal", "Top.y", "--json",
            ],
            ..source(
                "cell Top(d: in Bit, q: out Bit) { q := d }\n",
                "cell Top(d: in Bit, y: out Bit) { y := d }\n",
            )
        },
    },
    Explanation {
        code: "E_TRACE",
        summary: "The waveform could not be read or queried as requested.",
        suggestion: "Check the reported VCD line, scope, signal names and tick range. This trace producer must use the identifier declared for y at every change.",
        example: Example {
            file: "capture.vcd",
            args: &["trace", "--vcd", "capture.vcd", "--json"],
            ..source(wave!("1?"), wave!("1!"))
        },
    },
    Explanation {
        code: "E_TRACE_MISMATCH",
        summary: "Two recordings disagree at a selected sample.",
        suggestion: "For a regular trace, read mismatch.path, left_tick, right_tick and context. With --case or --witness, read comparison.first_difference and its phase. Look up the path in signals for the source location. A clocked assertion can detect the effect on a later edge. Confirm the alignment and drives before changing the design.",
        example: Example {
            file: "capture.vcd",
            args: &[
                "trace",
                "--vcd",
                "capture.vcd",
                "--compare",
                "expected.vcd",
                "--json",
            ],
            supporting_file: Some(Fixture {
                file: "expected.vcd",
                contents: wave!("1!"),
            }),
            ..source(wave!("0!"), wave!("1!"))
        },
    },
];
