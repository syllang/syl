use super::{Example, Explanation, Fixture};

pub(super) const fn source(before: &'static str, after: &'static str) -> Example {
    Example {
        file: "top.syl",
        severity: "error",
        args: &["check", "--no-std", "top.syl"],
        after_args: None,
        before,
        after,
        supporting_file: None,
        additional_files: &[],
    }
}

const fn manifest(before: &'static str, after: &'static str) -> Example {
    Example {
        file: "syl.toml",
        severity: "error",
        args: &["check", "--no-std", "--manifest", "syl.toml", "top.syl"],
        after_args: None,
        additional_files: &[],
        before,
        after,
        supporting_file: Some(Fixture {
            file: "top.syl",
            contents: "cell Top() {}\n",
        }),
    }
}

// Every entry is run before and after the change in the CLI integration tests.
pub(super) static ENTRIES: &[Explanation] = &[
    Explanation {
        code: "E_USAGE",
        summary: "The command line could not be parsed.",
        suggestion: "Check the command's help for required arguments, allowed values and conflicts. A native test needs at least one cycle after reset.",
        example: Example {
            args: &[
                "--machine",
                "test",
                "--no-std",
                "top.syl",
                "--json",
                "--cycles",
                "0",
            ],
            after_args: Some(&[
                "--machine",
                "test",
                "--no-std",
                "top.syl",
                "--json",
                "--cycles",
                "1",
            ]),
            ..source(
                "cell TestClock(clk: in Clock) {}\n",
                "cell TestClock(clk: in Clock) {}\n",
            )
        },
    },
    Explanation {
        code: "E_SYNTAX_PARSE",
        summary: "The parser expected another token or expression.",
        suggestion: "Start with the first error. Check the preceding statement for a missing expression, separator or closing delimiter.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { y := }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\n",
        ),
    },
    Explanation {
        code: "E_MANIFEST_PARSE",
        summary: "The project manifest could not be parsed.",
        suggestion: "Inspect the reported TOML line and the line just before it. Check table headers, quotes and arrays.",
        example: manifest(
            "[project\nname = \"demo\"\n",
            "[project]\nname = \"demo\"\n",
        ),
    },
    Explanation {
        code: "E_MANIFEST_INVALID",
        summary: "A project setting failed validation.",
        suggestion: "Follow the diagnostic to the offending setting. Check for blank names and paths, and resolve relative paths from the manifest directory.",
        example: manifest("[project]\nname = \" \"\n", "[project]\nname = \"demo\"\n"),
    },
    Explanation {
        code: "E_IMPORT_RESOLVE",
        summary: "An imported module could not be resolved.",
        suggestion: "Check the module path against the source filename and configured workspace, package and standard library roots. Verify the imported item's spelling.",
        example: Example {
            supporting_file: Some(Fixture {
                file: "types.syl",
                contents: "bundle Packet { valid: Bit }\n",
            }),
            ..source(
                "use missing.Packet\ncell Top(p: in Packet, y: out Bit) { y := p.valid }\n",
                "use types.Packet\ncell Top(p: in Packet, y: out Bit) { y := p.valid }\n",
            )
        },
    },
    Explanation {
        code: "E_MIDDLE_UNRESOLVED_NAME",
        summary: "The referenced name could not be resolved in this scope.",
        suggestion: "Compare the spelling and case with nearby declarations. Check whether a declaration or import is missing or belongs to another scope.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { y := xx }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_UNKNOWN_TYPE",
        summary: "The type name is unavailable in this scope.",
        suggestion: "Check the spelling and case of built-in types, generic parameters and imported type declarations.",
        example: source(
            "cell Copy(x: in Bit, y: out Bitt) { y := x }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_TYPE_MISMATCH",
        summary: "A value or argument does not match the expected type.",
        suggestion: "Compare the expected and actual types, including width and signedness. Preserve all bits when the receiver needs the full value. This example selects only the low four bits by design.",
        example: source(
            "cell LowNibble(x: in UInt<8>, y: out UInt<4>) { y := x }\n",
            "cell LowNibble(x: in UInt<8>, y: out UInt<4>) { y := x[3:0] }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_LITERAL_OUT_OF_RANGE",
        summary: "The literal lies outside the representable range of the target type.",
        suggestion: "Check the value and signedness. Widen the destination to preserve the intended value, and verify the widths of connected ports. An unsigned three-bit value can represent only 0 through 7.",
        example: source(
            r#"cell Bias(y: out UInt<4>) {
    signal v: UInt<3> := 8
    y := zext<4>(v)
}
"#,
            r#"cell Bias(y: out UInt<4>) {
    signal v: UInt<4> := 8
    y := v
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_INVALID_MATCH",
        summary: "A match expression has invalid, repeated or incomplete patterns.",
        suggestion: "Check the patterns against the type being matched. Include every required variant exactly once or provide an appropriate fallback.",
        example: source(
            "enum Op { Idle, Send }\nmap active(op: Op) -> Bit = match op { .Send => 1, }\n",
            "enum Op { Idle, Send }\nmap active(op: Op) -> Bit = match op { .Send => 1, .Idle => 0, }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_NEXT_TARGET_NOT_REG",
        summary: "The target of next is not a register.",
        suggestion: "Use a continuous drive for a combinational output. For clocked state, declare a register, drive its next value and connect its current value to the output.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { next y := x }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_COMBINATIONAL_CYCLE",
        summary: "A combinational path feeds back into itself.",
        suggestion: "Trace the dependency chain and remove accidental feedback. If the circuit must remember a previous value, use a register and review the resulting clock, reset and latency.",
        example: source(
            r#"cell Hold(clk: in Clock, rst: in Reset, en: in Bit, d: in Bit, y: out Bit) {
    signal q: Bit
    q := select priority { en => d, default => q, }
    y := q
}
"#,
            r#"cell Hold(clk: in Clock, rst: in Reset, en: in Bit, d: in Bit, y: out Bit) {
    reg q: Bit reset(rst, 0)
    next q := select priority { en => d, default => q, }
    y := q
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_CONST_CYCLE",
        summary: "A constant depends on itself, directly or through other definitions.",
        suggestion: "Trace the constant dependencies and break the cycle with an independent value or parameter.",
        example: source(
            "const W: nat = W + 1\n",
            "const DATA_BITS: nat = 8\nconst W: nat = DATA_BITS + 1\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_CONST_WORD_LIMIT",
        summary: "A hardware constant exceeds the width or arithmetic budget for compile-time evaluation.",
        suggestion: "Keep each constant within 1,048,576 bits and each expression within 4,194,304 operations on 64-bit words. Check shift counts and operand widths, especially for multiplication and division. Move calculations that need runtime inputs into the circuit.",
        example: source(
            "const Mask: UInt<1048577> = 1\n",
            "const Mask: UInt<256> = 1\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_BOOL_IN_HARDWARE_VALUE",
        summary: "A compile-time bool is being used as a hardware value.",
        suggestion: "Use Bit values for hardware signals. To choose hardware at elaboration time, use a bool condition in an if statement.",
        example: source(
            "cell Flag() { signal enabled: bool := true }\n",
            "cell Flag() { signal enabled: Bit := 1 }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_ELAB_IF_REQUIRES_BOOL",
        summary: "An elaboration-time if needs a bool condition.",
        suggestion: "Use a bool parameter for a design-time choice. For a runtime Bit, drive the result with a select expression that covers both outcomes.",
        example: source(
            r#"cell Gate(en: in Bit, d: in Bit, y: out Bit) {
    if en { y := d } else { y := 0 }
}
"#,
            r#"cell Gate(en: in Bit, d: in Bit, y: out Bit) {
    y := select priority { en => d, default => 0, }
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_SELECT_REQUIRES_DEFAULT",
        summary: "A hardware select is missing its fallback value.",
        suggestion: "Add a default arm with the intended output for cycles when no guard is true. To hold a register, use its current value as the fallback for its next drive.",
        example: source(
            r#"cell Gate(en: in Bit, d: in Bit, y: out Bit) {
    y := select priority { en => d, }
}
"#,
            r#"cell Gate(en: in Bit, d: in Bit, y: out Bit) {
    y := select priority { en => d, default => 0, }
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_NOT_DRIVABLE",
        summary: "This scope cannot drive the selected target.",
        suggestion: "Check the direction of the port or interface view and the two sides of the assignment. Drive a local signal or an output you own.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { x := y }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_MISSING_ARGUMENT",
        summary: "A function or map call leaves a parameter without an argument.",
        suggestion: "Supply a value by position or parameter name. Method syntax supplies the `this` receiver. Pass other values explicitly, even when a caller signal has the same name.",
        example: source(
            "map mask(x: Bit, enabled: Bit) -> Bit = x and enabled\ncell Top(x: in Bit, enabled: in Bit) -> y: Bit { y := mask(x) }\n",
            "map mask(x: Bit, enabled: Bit) -> Bit = x and enabled\ncell Top(x: in Bit, enabled: in Bit) -> y: Bit { y := mask(x, enabled: enabled) }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_MISSING_INPUT",
        summary: "A placed cell has an input with no connection.",
        suggestion: "Connect the named port to a value of the declared type. For an interface, check each field direction in the selected view. Even an outgoing stream may need a ready input.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { y := x }\ncell Top(d: in Bit, q: out Bit) { place Copy(y: q) }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\ncell Top(d: in Bit, q: out Bit) { place Copy(x: d, y: q) }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_INVALID_DISCONNECT",
        summary: "A bare `_` cannot leave this connection open.",
        suggestion: "Use an unbound `_` in `place` only for an output or a view whose fields are all outputs. Connect inputs, inouts and reverse signals such as ready. Supply real bindings for `inplace`.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { y := x }\ncell Top(d: in Bit) { place Copy(x: _, y: _) }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\ncell Top(d: in Bit) { place Copy(x: d, y: _) }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_UNKNOWN_PARAMETER",
        summary: "A named argument does not match a parameter or port on the callee.",
        suggestion: "Check the callee declaration. Use its parameter or port name on the left and a value from the caller on the right.",
        example: source(
            r#"cell Copy(x: in Bit) -> y: Bit { y := x }
cell Top(d: in Bit, y: out Bit) {
    let q = place Copy(input: d)
    y := q
}
"#,
            r#"cell Copy(x: in Bit) -> y: Bit { y := x }
cell Top(d: in Bit, y: out Bit) {
    let q = place Copy(x: d)
    y := q
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_DUPLICATE_AGGREGATE_FIELD",
        summary: "The same field name occurs twice in one declaration, view or aggregate literal.",
        suggestion: "Compare the highlighted names. Keep each field once in its declaration or view and provide one value per field in a literal.",
        example: source(
            r#"bundle Pair { left: Bit, right: Bit }
cell Build(a: in Bit, p: out Pair) {
    p := Pair { left: a, left: not a, right: 0 }
}
"#,
            r#"bundle Pair { left: Bit, right: Bit }
cell Build(a: in Bit, p: out Pair) {
    p := Pair { left: a, right: 0 }
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER",
        summary: "Multiple drivers can write overlapping parts of the same hardware object.",
        suggestion: "Compare the primary and related locations, including any instance ports and slices. Remove a genuinely redundant drive. If distinct values are intentional, select between them in a single drive.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) {\n    y := x\n    y := x\n}\n",
            "cell Copy(x: in Bit, y: out Bit) {\n    y := x\n}\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_UNDRIVEN_OUT",
        summary: "The compiler cannot establish that every part of an output is driven.",
        suggestion: "Check every elaboration branch and each bit or field. Supply the intended missing drivers or assign the whole output once.",
        example: source(
            "cell Word(y: out UInt<2>) { y[0] := 1 }\n",
            "cell Word(y: out UInt<2>) { y[0] := 1 y[1] := 0 }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_UNDRIVEN_READ",
        summary: "A read depends on bits or fields without a proven driver.",
        suggestion: "Trace each field back to its producer. A placed interface can require a return path from the consumer. This receiver is always ready, so it drives ready high.",
        example: source(
            r#"interface Link { data: Bit ready: Bit view src { out data in ready } }
cell Sender() -> tx: Link.src { tx.data := tx.ready }
cell Top() -> y: Bit {
    let tx = place Sender()
    y := tx.data
}
"#,
            r#"interface Link { data: Bit ready: Bit view src { out data in ready } }
cell Sender() -> tx: Link.src { tx.data := tx.ready }
cell Top() -> y: Bit {
    let tx = place Sender()
    tx.ready := 1
    y := tx.data
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_UNDRIVEN_SIGNAL",
        summary: "A local signal lacks complete driver coverage.",
        suggestion: "Drive the signal from its intended producer. Remove an unused declaration only after checking that no consumer depends on it.",
        example: source(
            "cell Copy(x: in Bit, y: out Bit) { signal tmp: Bit y := x }\n",
            "cell Copy(x: in Bit, y: out Bit) { y := x }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
        summary: "The selected index or slice is outside its object or cannot be proven in range.",
        suggestion: "Count from zero and check the declared width or array length. Verify the bounds for every legal parameter value.",
        example: source(
            "cell HighBit(x: in UInt<2>, y: out Bit) { y := x[2] }\n",
            "cell HighBit(x: in UInt<2>, y: out Bit) { y := x[1] }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_BOUNDS_UNRESOLVED",
        summary: "A concrete instance has a projection whose bounds could not be proved.",
        suggestion: "Check the reported parameters and loop range. Use an index within the selected width or a guard whose active iterations can be determined.",
        example: source(
            r#"cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {
    for i in 0..C {
        if i % 50021 == 1024 { q[7] := d }
    }
}
cell Top(q: inout [4] Bit, d: in Bit) {
    place Drive<2, 50000>(q: q, d: d)
}
"#,
            r#"cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {
    for i in 0..C {
        if i % 50021 == 1024 { q[3] := d }
    }
}
cell Top(q: inout [4] Bit, d: in Bit) {
    place Drive<2, 50000>(q: q, d: d)
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_CONTINUOUS_DRIVE_TO_REG",
        summary: "A register is the target of a continuous drive.",
        suggestion: "For state updated at a clock edge, drive its next value. If an instance or memory operation must drive a wire, connect a signal first and check whether another cycle of latency is intended.",
        example: source(
            r#"cell Delay(clk: in Clock, d: in Bit, y: out Bit) {
    reg q: Bit
    q := d
    y := q
}
"#,
            r#"cell Delay(clk: in Clock, d: in Bit, y: out Bit) {
    reg q: Bit
    next q := d
    y := q
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_DUPLICATE_NEXT_DRIVER",
        summary: "A register has conflicting next-state drivers.",
        suggestion: "Combine the alternatives into one next drive. Check the intended priority and the value held when no enable is asserted.",
        example: source(
            r#"cell Delay(clk: in Clock, en: in Bit, d: in Bit) {
    reg q: Bit
    next q := 0
    next q := d
}
"#,
            r#"cell Delay(clk: in Clock, en: in Bit, d: in Bit) {
    reg q: Bit
    next q := select priority { en => d, default => 0, }
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_REGISTER_REQUIRES_CLOCK",
        summary: "The register has no uniquely determined clock.",
        suggestion: "Expose the intended Clock input. For multiple clocks, check the register's reset domain against the clock domains.",
        example: source(
            "cell Delay(d: in Bit, y: out Bit) { reg q: Bit next q := d y := q }\n",
            "cell Delay(clk: in Clock, d: in Bit, y: out Bit) { reg q: Bit next q := d y := q }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_RESET_DOMAIN_MISMATCH",
        summary: "The register's reset and clock belong to different domains.",
        suggestion: "Connect the reset for the selected clock domain. Check the upstream reset wiring and its release sequence before changing domain annotations.",
        example: source(
            r#"cell Delay<A: Domain, B: Domain>(clk: in Clock<A>, ra: in Reset<A>, rb: in Reset<B>, d: in Bit) {
    reg q: Bit reset(rb, 0)
    next q := d
}
"#,
            r#"cell Delay<A: Domain, B: Domain>(clk: in Clock<A>, ra: in Reset<A>, rb: in Reset<B>, d: in Bit) {
    reg q: Bit reset(ra, 0)
    next q := d
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_CDC_VIOLATION",
        summary: "Clock-domain checks found an unverified crossing or synchronizer.",
        suggestion: "Check the launch and sampling clocks. Sample a local observation in the producer domain. For an intentional crossing, choose a verified synchronizer for a stable single-bit level or a handshake or asynchronous FIFO for data transfers.",
        example: source(
            r#"cell Trace<A: Domain, B: Domain>(a: in Clock<A>, b: in Clock<B>, rst: in Reset<A>, d: in Bit) {
    reg q: Bit reset(rst, 0)
    next q := d
    log(clk: b, "{q}")
}
"#,
            r#"cell Trace<A: Domain, B: Domain>(a: in Clock<A>, b: in Clock<B>, rst: in Reset<A>, d: in Bit) {
    reg q: Bit reset(rst, 0)
    next q := d
    log(clk: a, "{q}")
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_ASSERT_REQUIRES_CLOCK",
        summary: "The assertion needs a sampling clock.",
        suggestion: "Provide a Clock port. With multiple clocks, use an explicit clk argument in the domain that produces the checked value.",
        example: source(
            "cell Check(ok: in Bit) { assert(ok) }\n",
            "cell Check(clk: in Clock, ok: in Bit) { assert(clk: clk, ok) }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_DIRECT_DRIVE_TO_MEM",
        summary: "A memory requires a write port.",
        suggestion: "Use mem_write with the memory, clock, enable, address and data. Check that the address covers the intended depth and the payload matches the element type.",
        example: source(
            r#"cell Store(clk: in Clock, en: in Bit, i: in UInt<4>, d: in UInt<8>) {
    mem words: [16] UInt<8>
    words[i] := d
}
"#,
            r#"cell Store(clk: in Clock, en: in Bit, i: in UInt<4>, d: in UInt<8>) {
    mem words: [16] UInt<8>
    mem_write(words, clk, en, i, d)
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_MEMORY_REQUIRES_ARRAY_TYPE",
        summary: "A memory declaration needs an array type with a depth and element type.",
        suggestion: "Declare the number of entries separately from the width of each word. Match the data and address ports to the chosen geometry.",
        example: source(
            r#"cell Store(clk: in Clock, en: in Bit, i: in UInt<4>, d: in UInt<8>) {
    mem words: UInt<8>
    mem_write(words, clk, en, i, d)
}
"#,
            r#"cell Store(clk: in Clock, en: in Bit, i: in UInt<4>, d: in UInt<8>) {
    mem words: [16] UInt<8>
    mem_write(words, clk, en, i, d)
}
"#,
        ),
    },
    Explanation {
        code: "E_MIDDLE_SOFTWARE_OP_IN_HARDWARE",
        summary: "The expression uses a compile-time operator in hardware.",
        suggestion: "Check the operand types. For two hardware Bits, use `and` for conjunction or `or` for disjunction.",
        example: source(
            "cell Gate(en: in Bit, d: in Bit, y: out Bit) { y := en && d }\n",
            "cell Gate(en: in Bit, d: in Bit, y: out Bit) { y := en and d }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_ASSERT_CONDITION_MUST_BE_BIT",
        summary: "An assertion needs a single hardware Bit condition.",
        suggestion: "Write an explicit comparison for the property you want to check. Compare a multi-bit signal with zero only when zero is the expected value.",
        example: source(
            "cell CheckIdle(clk: in Clock, busy: in UInt<4>) { assert(busy) }\n",
            "cell CheckIdle(clk: in Clock, busy: in UInt<4>) { assert(busy eq 0) }\n",
        ),
    },
    Explanation {
        code: "E_MIDDLE_FORMAT",
        summary: "A formatted hardware message is invalid.",
        suggestion: "Check braces, placeholder expressions and format specifiers at the reported location. Start with a bare placeholder to isolate formatting from the value being logged.",
        example: source(
            "cell Trace(clk: in Clock, d: in Bit) { log(\"{d:nope}\") }\n",
            "cell Trace(clk: in Clock, d: in Bit) { log(\"{d}\") }\n",
        ),
    },
    Explanation {
        code: "E_FMT",
        summary: "The formatting check found files that would change.",
        suggestion: "Run sylc fmt on the listed sources, review the diff and repeat the check.",
        example: Example {
            args: &["fmt", "--check", "--no-std", "top.syl"],
            ..source(
                "cell Top(y: out Bit) {y:=1}\n",
                "cell Top(y: out Bit) {\n    y := 1\n}\n",
            )
        },
    },
    Explanation {
        code: "E_RESOURCE",
        summary: "The selected memory image is missing, malformed or inconsistent with the requested instance.",
        suggestion: "Match the resource key to the exact @mem_init_file path. Resolve project paths from the manifest directory and --resource paths from the working directory. Verify the file bytes against the expected SHA-256. An override must still match a project pin.",
        example: Example {
            file: "firmware.hex",
            after_args: None,
            severity: "error",
            args: &[
                "sim",
                "--no-std",
                "--manifest",
                "syl.toml",
                "top.syl",
                "--top",
                "Top",
                "--cycles",
                "1",
            ],
            before: "a5\n",
            after: "5a\n",
            supporting_file: Some(Fixture {
                file: "top.syl",
                contents: r#"cell Top(clk: in Clock) -> q: UInt<8> {
    @mem_init_file("rom.hex") mem words: [1] UInt<8>
    q := mem_read_comb(words, 0)
}
"#,
            }),
            additional_files: &[Fixture {
                file: "syl.toml",
                contents: r#"schema_version = 1
[resources."rom.hex"]
path = "firmware.hex"
sha256 = "78920d88476cd69fb408660be4e354456f1eef451f709832dafb1fe2b1141a68"
"#,
            }],
        },
    },
    Explanation {
        code: "E_SIM",
        summary: "Simulation setup or execution failed.",
        suggestion: "Check the reported step or cycle. Verify stimulus port names, widths and clock pulses. For a reference model mismatch, compare the expected and observed bits at the reported sample. In this example ready must be high after one active edge.",
        example: Example {
            args: &[
                "sim",
                "--no-std",
                "top.syl",
                "--top",
                "Top",
                "--stimulus",
                "steps.json",
            ],
            supporting_file: Some(Fixture {
                file: "steps.json",
                contents: r#"[{"drive":{"rst":1},"clocks":["clk"]},
 {"drive":{"rst":0},"clocks":["clk"]},
 {"clocks":["clk"]}]"#,
            }),
            ..source(
                r#"cell Top(clk: in Clock, rst: in Reset) {
    reg ready: Bit reset(rst, 0)
    next ready := 0
    reg seen: Bit reset(rst, 0)
    next seen := 1
    assert((not seen) or ready)
}
"#,
                r#"cell Top(clk: in Clock, rst: in Reset) {
    reg ready: Bit reset(rst, 0)
    next ready := 1
    reg seen: Bit reset(rst, 0)
    next seen := 1
    assert((not seen) or ready)
}
"#,
            )
        },
    },
    Explanation {
        code: "W_SIM_UNIQUE",
        summary: "More than one guard in a unique selection was true in simulation.",
        suggestion: "Inspect the guards at the reported cycle. Make them mutually exclusive or use a priority selection if ordering is intentional. Run with --strict-unique to fail on overlaps.",
        example: Example {
            args: &["sim", "--no-std", "top.syl", "--top", "Top"],
            severity: "warning",
            ..source(
                "cell Top(x: in Bit, y: out Bit) {\n    y := select unique { x eq 0 => 1, not x => 0, default => 0, }\n}\n",
                "cell Top(x: in Bit, y: out Bit) {\n    y := select unique { x eq 0 => 1, x eq 1 => 0, default => 0, }\n}\n",
            )
        },
    },
    Explanation {
        code: "E_TEST",
        summary: "The hardware test runner could not complete a passing run.",
        suggestion: "Inspect the test --json results when available. Check selection, clock and reset inputs, stimulus and individual failure messages. A self-contained test must drive its own data signals.",
        example: Example {
            args: &["test", "--no-std", "top.syl", "--json"],
            ..source(
                r#"cell TestGate(clk: in Clock, x: in Bit) {
    signal y: Bit := x and 1
    assert(y eq x)
}
"#,
                r#"cell TestGate(clk: in Clock, rst: in Reset) {
    reg x: Bit reset(rst, 0)
    next x := not x
    signal y: Bit := x and 1
    assert(y eq x)
}
"#,
            )
        },
    },
];
