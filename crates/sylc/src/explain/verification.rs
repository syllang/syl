//! Isolate the failing input or the faulty DUT. Plan cases keep the expected
//! hardware behavior fixed, including observer and coverage requirements.
use super::{Example, Explanation, Fixture, catalog::source};

const INVERT: &str = "cell Invert(d: in Bit, y: out Bit) { y := not d }\n";
const BUFFER: &str = "cell Invert(d: in Bit, y: out Bit) { y := d }\n";
const PLAN: &[&str] = &[
    "test",
    "top.syl",
    "--no-std",
    "--plan",
    "plan.json",
    "--json",
];
const ONE_CHECK: &str =
    r#"{"schema_version":1,"top":"Invert","steps":[{"drive":{"d":1},"expect":{"y":0}}]}"#;

const fn plan(dut: &'static str, before: &'static str, after: &'static str) -> Example {
    Example {
        args: PLAN,
        file: "plan.json",
        supporting_file: Some(Fixture {
            file: "top.syl",
            contents: dut,
        }),
        ..source(before, after)
    }
}

const fn design(plan: &'static str, before: &'static str, after: &'static str) -> Example {
    Example {
        args: PLAN,
        supporting_file: Some(Fixture {
            file: "plan.json",
            contents: plan,
        }),
        ..source(before, after)
    }
}

pub(super) static ENTRIES: &[Explanation] = &[
    Explanation {
        code: "E_TEST_PLAN",
        summary: "The test plan could not be prepared or executed.",
        suggestion: "Follow the reported JSON path. Check schema version, port names, directions, widths and clock declarations. Put driven inputs in drive and sampled outputs in expect.",
        example: plan(
            INVERT,
            r#"{"schema_version":1,"top":"Invert","steps":[{"drive":{"y":1},"expect":{"y":0}}]}"#,
            ONE_CHECK,
        ),
    },
    Explanation {
        code: "E_TEST_EXPECT",
        summary: "A sampled value differed from a step's expected output.",
        suggestion: "Inspect failure.step, tick, phase, expected and observed in the JSON report. Export --replay and --failure-vcd to trace the first divergence. In this inverter the DUT omitted the inversion.",
        example: design(ONE_CHECK, BUFFER, INVERT),
    },
    Explanation {
        code: "E_TEST_ASSERT",
        summary: "A hardware assertion failed during the test plan.",
        suggestion: "Use failure.path and the source span to locate the property. Inspect inputs and state at the attempted edge. Rerun the same plan and seed after repairing the design.",
        example: design(
            r#"{"schema_version":1,"top":"Guard","clocks":{"clk":{"period":1}},"steps":[{"drive":{"d":1}}]}"#,
            "cell Guard(clk: in Clock, d: in Bit) { signal inv: Bit := d assert(inv xor d) }\n",
            "cell Guard(clk: in Clock, d: in Bit) { signal inv: Bit := not d assert(inv xor d) }\n",
        ),
    },
    Explanation {
        code: "E_TEST_UNKNOWN",
        summary: "An unknown value reached a check that needs a definite result.",
        suggestion: "Trace X or Z back through the sampled inputs, reset, storage and drivers. Here the test must drive a known low level at the assertion edge.",
        example: plan(
            "cell Guard(clk: in Clock, d: in Bit) { assert(not d) }\n",
            r#"{"schema_version":1,"top":"Guard","clocks":{"clk":{"period":1}},"steps":[{"drive":{"d":"x"}}]}"#,
            r#"{"schema_version":1,"top":"Guard","clocks":{"clk":{"period":1}},"steps":[{"drive":{"d":0}}]}"#,
        ),
    },
    Explanation {
        code: "E_TEST_UNIQUE",
        summary: "The test observed overlapping guards in a unique selection.",
        suggestion: "Check every true guard for the reported inputs. Make the cases mutually exclusive if the design requires a unique choice.",
        example: design(
            ONE_CHECK,
            "cell Invert(d: in Bit, y: out Bit) { y := select unique { d => 0, d eq 1 => 1, default => 0, } }\n",
            "cell Invert(d: in Bit, y: out Bit) { y := select unique { d => 0, not d => 1, default => 0, } }\n",
        ),
    },
    Explanation {
        code: "E_TEST_MONITOR",
        summary: "An enabled monitor saw an unexpected output.",
        suggestion: "Locate failure.observer and the sampling phase. Check the enable condition and the value at that sample. A monitor with a clock samples before its edge.",
        example: design(
            r#"{"schema_version":1,"top":"Invert",
  "monitors":{"active":{"when":{"d":1},"expect":{"y":0}}},
  "steps":[{"drive":{"d":1}}]}"#,
            BUFFER,
            INVERT,
        ),
    },
    Explanation {
        code: "E_TEST_SCOREBOARD",
        summary: "The scoreboard detected an incorrect, unexpected or missing transaction.",
        suggestion: "Inspect the zero-based failure.transaction and the matched, expected and observed counts. Check ordering and handshake enables before changing the expected sequence.",
        example: design(
            r#"{"schema_version":1,"top":"Invert",
  "scoreboards":{"results":{"port":"y","expected":[1,0]}},
  "steps":[{"drive":{"d":0}},{"drive":{"d":1}}]}"#,
            BUFFER,
            INVERT,
        ),
    },
    Explanation {
        code: "E_TEST_COVERAGE",
        summary: "A coverage bin failed to reach its minimum hit count.",
        suggestion: "Compare hits with min_hits and exercise the missed condition deliberately. Keep the required coverage and rerun the plan with its seed. A stimulus trace alone has no coverage verdict.",
        example: plan(
            INVERT,
            r#"{"schema_version":1,"top":"Invert","coverage":{"zero":{"when":{"y":0}}},
  "steps":[{"drive":{"d":0},"expect":{"y":1}}]}"#,
            r#"{"schema_version":1,"top":"Invert","coverage":{"zero":{"when":{"y":0}}},
  "steps":[{"drive":{"d":0},"expect":{"y":1}},{"drive":{"d":1},"expect":{"y":0}}]}"#,
        ),
    },
    Explanation {
        code: "E_TEST_TIMEOUT",
        summary: "A wait or handshake did not complete within its tick budget.",
        suggestion: "Inspect the last attempted tick. Check scheduled clocks, reset release and the required signal levels. Increase the bound only when the specified latency justifies it.",
        example: design(
            r#"{"schema_version":1,"top":"Invert",
  "steps":[{"drive":{"d":1},"wait":{"until":{"y":0},"timeout":2},"expect":{"y":0}}]}"#,
            BUFFER,
            INVERT,
        ),
    },
    Explanation {
        code: "E_TEST_EMPTY",
        summary: "The plan left required clocks or checks unexercised.",
        suggestion: "Confirm the clock fires, reset releases and monitor conditions become true. Inspect monitor hit counts. This monitor needs a tick with d high.",
        example: plan(
            INVERT,
            r#"{"schema_version":1,"top":"Invert",
  "monitors":{"active":{"when":{"d":1},"expect":{"y":0}}},
  "steps":[{"drive":{"d":0}}]}"#,
            r#"{"schema_version":1,"top":"Invert",
  "monitors":{"active":{"when":{"d":1},"expect":{"y":0}}},
  "steps":[{"drive":{"d":0}},{"drive":{"d":1}}]}"#,
        ),
    },
];
