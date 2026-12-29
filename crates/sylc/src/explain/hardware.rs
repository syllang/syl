//! Hardware examples share complete cells so one change isolates each rule.
use super::{Example, Explanation, catalog::source};

macro_rules! controller {
    ($update:literal) => {
        concat!(
            "enum Phase { Idle, Run }\n",
            "@fsm(mode)\n",
            "cell Job(clk: in Clock, rst: in Reset) -> state: Phase {\n",
            "    reg mode: Phase reset(rst, Phase.Idle)\n",
            "    next mode := ",
            $update,
            "\n",
            "    state := mode\n",
            "}\n"
        )
    };
}

const TOGGLE: &str =
    controller!("match mode { .Idle => Phase.Run, .Run => Phase.Idle, _ => Phase.Idle }");

macro_rules! delay {
    ($stages:literal, $reset:literal, $input:literal) => {
        concat!(
            "@pipeline(x, en, y, valid, ", $stages, ")\n",
            "cell Delay(clk: in Clock, rst: in Reset, x: in Bit, en: in Bit, y: out Bit, valid: out Bit) {\n",
            "    reg data: Bit reset(rst, 0)\n",
            "    reg full: Bit reset(rst, ", $reset, ")\n",
            "    next data := ", $input, "\n",
            "    next full := en\n",
            "    y := data\n",
            "    valid := full\n",
            "}\n"
        )
    };
}

const DELAY: &str = delay!(1, 0, "x");

const fn inout(before: &'static str, after: &'static str) -> Example {
    Example {
        args: &["emit", "--no-std", "top.syl", "--top", "Top"],
        ..source(before, after)
    }
}

pub(super) static ENTRIES: &[Explanation] = &[
    Explanation {
        code: "E_MIDDLE_DYNAMIC_INOUT_CONNECTION",
        summary: "A placed bidirectional pin was connected through a run-time index.",
        suggestion: "Give every inout port a fixed net, using a constant or generate index. For a run-time choice, separate input sampling, output data and drive enable. This pin only drives data, so a direct indexed drive is sufficient.",
        example: inout(
            r#"cell Pin(io: inout Bit, d: in Bit) { io := d }
cell Top(q: inout [2]Bit, i: in Bit, d: in Bit) {
    place Pin(io: q[i], d: d)
}
"#,
            "cell Top(q: inout [2]Bit, i: in Bit, d: in Bit) { q[i] := d }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_HIDDEN_INOUT_ENABLE",
        summary: "An indexed inout drive receives a tri-state value through an intermediate signal or instance.",
        suggestion: "Follow the related location to the high-impedance driver. Pass its data and enable separately and select z() directly on the indexed pin. This keeps the selected lane released when the enable is low.",
        example: inout(
            r#"cell Top(q: inout [2]Bit, i: in Bit, en: in Bit, d: in Bit) {
    signal pin: Bit := select { en => d, default => z<Bit>() }
    q[i] := pin
}
"#,
            r#"cell Top(q: inout [2]Bit, i: in Bit, en: in Bit, d: in Bit) {
    q[i] := select { en => d, default => z<Bit>() }
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_INOUT_DECODE_LIMIT",
        summary: "An indexed inout drive needs too many selectable lanes.",
        suggestion: "Multiply the sizes of the run-time dimensions and compare the result with the reported limit. Use a fixed slice or smaller subarray where the interface permits. Here only bit zero of the selected row is wired, so the decoder selects 128 lanes instead of 8192.",
        example: inout(
            "cell Top(q: inout [128]UInt<64>, i: in UInt<7>, j: in UInt<6>) { q[i][j] := 0 }\n",
            "cell Top(q: inout [128]UInt<64>, i: in UInt<7>) { q[i][0] := 0 }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_NOT_READABLE",
        summary: "This port or interface field cannot be read in the current scope.",
        suggestion: "Check the port direction and active view. To assert a property of an outgoing value, give the internal value a name and use it for both the output drive and the assertion.",
        example: source(
            "cell Top(clk: in Clock, d: in Bit, y: out Bit) { y := d assert(y) }\n",
            r#"cell Top(clk: in Clock, d: in Bit, y: out Bit) {
    signal observed: Bit := d
    y := observed
    assert(observed)
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
        summary: "The selected type has no field with this name.",
        suggestion: "Check the field spelling and the type of the value. An interface view can select any subset of the interface's fields. Declare a new signal on the interface before listing it in a view.",
        example: source(
            "interface Link<T> { data:T valid:Bit view tap { in vaild } }\n",
            "interface Link<T> { data:T valid:Bit view tap { in valid } }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_DUPLICATE_VIEW",
        summary: "Two views in one interface have the same name.",
        suggestion: "Give each view a distinct name so each port selects one set of directions. If both declarations describe the same endpoint, combine their fields in a single view.",
        example: source(
            "interface Link { data:Bit view tx { out data } view tx { in data } }\n",
            "interface Link { data:Bit view tx { out data } view rx { in data } }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_FSM_MISSING_TRANSITION",
        summary: "A checked state machine lacks an explicit arm for a named state.",
        suggestion: "Give every declared state its own arm in the match on the state register. The wildcard is reserved for recovery from other encodings.",
        example: source(
            controller!("match mode { .Idle => Phase.Run, _ => Phase.Idle }"),
            TOGGLE,
        ),
    },
    Explanation {
        code: "E_MIDDLE_FSM_UNREACHABLE_STATE",
        summary: "A named state has no structural path from reset.",
        suggestion: "Follow transitions from the reset variant and check for an accidental hold or a disconnected cycle. Add the intended entry edge. A structural path alone does not establish that its guards can fire.",
        example: source(
            controller!("match mode { .Idle => mode, .Run => Phase.Idle, _ => Phase.Idle }"),
            TOGGLE,
        ),
    },
    Explanation {
        code: "E_MIDDLE_FSM_ILLEGAL_STATE",
        summary: "A state assignment, reset or recovery path has an invalid target.",
        suggestion: "Use a named variant of the register's enum for reset and recovery. Holding the current value in a wildcard arm could preserve an invalid encoding.",
        example: source(
            controller!("match mode { .Idle => Phase.Run, .Run => Phase.Idle, _ => mode }"),
            TOGGLE,
        ),
    },
    Explanation {
        code: "E_MIDDLE_FSM_UNSUPPORTED_TRANSITION",
        summary: "The checker cannot determine the next-state graph.",
        suggestion: "Match the current state register and make each transition explicit. Within a state, select a named target or hold the current register. This example should alternate between Idle and Run.",
        example: source(controller!("mode"), TOGGLE),
    },
    Explanation {
        code: "E_MIDDLE_PIPELINE_LATENCY_MISMATCH",
        summary: "The declared pipeline latency and the payload or valid register counts disagree.",
        suggestion: "Trace both paths from input to output. Add missing stages if the interface requires the declared latency. This single-stage design reports one cycle of latency.",
        example: source(delay!(2, 0, "x"), DELAY),
    },
    Explanation {
        code: "E_MIDDLE_PIPELINE_FLOW_MISMATCH",
        summary: "Payload and valid do not follow the declared pipeline controls.",
        suggestion: "Check the shared clock and reset, clear every valid register on reset, and align stall and flush behavior. A valid bit initialized high would advertise nonexistent data.",
        example: source(delay!(1, 1, "x"), DELAY),
    },
    Explanation {
        code: "E_MIDDLE_PIPELINE_UNSUPPORTED",
        summary: "The checker could not trace a direct transfer through the pipeline.",
        suggestion: "Separate arithmetic or logic from the checked delay. This pipeline should transfer x unchanged. If the inversion is intentional, put it in a separate stage outside the checked path.",
        example: source(delay!(1, 0, "not x"), DELAY),
    },
    Explanation {
        code: "E_MIDDLE_SYMBOLIC_LOOP_MUTATION",
        summary: "A loop with a symbolic bound mutates a variable declared outside it.",
        suggestion: "Derive the elaboration-time value from the parameter when possible. This loop counts one item for every index in 0..N, so its count is N.",
        example: source(
            r#"cell RejectThree<N: nat>() {
    var total: nat = 0
    for i in 0..N { total = total + 1 }
    if total == 3 { compile_error("three items unsupported") }
}
"#,
            r#"cell RejectThree<N: nat>() {
    if N == 3 { compile_error("three items unsupported") }
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_COMPILE_ERROR",
        summary: "A compile_error guard rejected the selected specialization.",
        suggestion: "Read the guard message and follow related locations to the concrete arguments. For signed fixed-point storage, reserve a sign bit in addition to the fractional bits. Here five output bits retain four fractional bits.",
        example: Example {
            args: &["check", "top.syl"],
            ..source(
                r#"use std.fixed.SFixed
use std.fixed.SFixedRescale
cell Top(x: in SFixed<8,4>) -> y: SFixed<4,4> {
    let scaled = place SFixedRescale<8,4,4,4>(x: x)
    y := scaled
}
"#,
                r#"use std.fixed.SFixed
use std.fixed.SFixedRescale
cell Top(x: in SFixed<8,4>) -> y: SFixed<5,4> {
    let scaled = place SFixedRescale<8,4,5,4>(x: x)
    y := scaled
}
"#,
            )
        },
    },
];
