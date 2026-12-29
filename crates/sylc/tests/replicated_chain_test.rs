#[path = "support/packed_test.rs"]
mod packed;

const REG: &str = r#"
    bundle Beat { data: UInt<8>, last: Bit }
    cell BeatReg<D: Domain>(
        clk: in Clock<D>, rst: in Reset<D>, din: in Beat, dout: out Beat,
    ) {
        reg q: Beat reset(rst, zero<Beat>())
        next q := din
        dout := q
    }
"#;
const DELAY: &str = r#"
    cell BeatDelay<N: nat = 2, D: Domain>(
        clk: in Clock<D>, rst: in Reset<D>, din: in Beat, dout: out Beat,
    ) {
        signal chain: [N + 1] Beat
        chain[0] := din
        let stages = for i in 0..N {
            place BeatReg<D>(clk: clk, rst: rst, din: chain[i], dout: chain[i + 1])
        }
        dout := chain[N]
    }
"#;

fn concrete() -> String {
    DELAY
        .replace("BeatDelay<N: nat = 2, ", "Fixed<")
        .replace("[N + 1]", "[3]")
        .replace("0..N", "0..2")
        .replace("chain[N]", "chain[2]")
}

#[test]
fn register_chain_latency_matches_each_instantiated_depth() {
    let source = format!(
        "{REG} {DELAY} {} {}",
        concrete(),
        r#"
        cell Top<D: Domain>(
            clk: in Clock<D>, rst: in Reset<D>, din: in Beat,
            fixed: out Beat, bypass: out Beat, first: out Beat, third: out Beat,
        ) {
            place Fixed<D>(clk: clk, rst: rst, din: din, dout: fixed)
            place BeatDelay<0, D>(clk: clk, rst: rst, din: din, dout: bypass)
            place BeatDelay<1, D>(clk: clk, rst: rst, din: din, dout: first)
            place BeatDelay<3, D>(clk: clk, rst: rst, din: din, dout: third)
        }
        "#
    );
    let mut history = [0; 3];
    let stimulus: Vec<_> = (0..20)
        .map(|cycle| {
            let rst = u32::from(cycle % 11 == 0);
            let din = (cycle * 143 + 7) & 511;
            history = if rst == 1 { [0; 3] } else { [din, history[0], history[1]] };
            serde_json::json!({
                "drive": {"rst": rst, "din": din}, "clocks": ["clk"],
                "expect": {"fixed": history[1], "bypass": din, "first": history[0], "third": history[2]}
            })
        })
        .collect();
    packed::verify(
        &source,
        &stimulus,
        r#"module bench;
            reg clk = 0, rst;
            reg [8:0] din;
            reg [26:0] expected;
            wire [8:0] fixed, bypass, first, third;
            Top dut(.*);
            initial begin
                for (int n = 0; n < 20; n++) begin
                    rst = (n % 11 == 0);
                    din = n * 143 + 7;
                    expected = rst ? 0 : {expected[17:0], din};
                    #1 clk = 1;
                    #1;
                    if ({third, fixed, first} !== expected || bypass !== din)
                        $fatal(1, "bad delay at cycle %d", n);
                    clk = 0;
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn a_shifted_loop_cannot_hide_overlap_holes_or_an_invalid_endpoint() {
    let overlap = "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER";
    let missing = "E_MIDDLE_UNDRIVEN_SIGNAL";
    let outside = "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS";
    for delay in [DELAY.to_string(), concrete()] {
        let design = format!("{REG} {delay}");
        packed::reject(&design.replace("chain[0] := din", ""), missing);
        packed::reject(&design.replace("chain[i + 1]", "chain[i + 2]"), outside);
        packed::reject(&design.replace("chain[i + 1]", "chain[i]"), overlap);
        packed::reject(
            &design.replace("chain[0] := din", "chain[0] := din chain[1] := din"),
            overlap,
        );
    }
    let design = format!("{REG} {DELAY}");
    packed::reject(&design.replace("chain[N]", "chain[N + 1]"), outside);
    packed::reject(
        &design
            .replace("chain[N]", "chain[M]")
            .replace("N: nat", "M: nat = 2, N: nat"),
        outside,
    );
    packed::reject(&design.replace("[N + 1]", "[N + 2]"), missing);
    packed::reject(
        &design.replace("chain[0] := din", "chain[1] := din"),
        missing,
    );
}

#[test]
fn branches_and_symbolic_word_widths_preserve_the_prefix_of_a_shifted_loop() {
    let source = r#"
        cell WordReg<W: nat = 8, D: Domain>(
            clk: in Clock<D>, rst: in Reset<D>, din: in UInt<W>, dout: out UInt<W>,
        ) {
            reg q: UInt<W> reset(rst, zero<UInt<W>>())
            next q := din
            dout := q
        }
        cell Shifted<N: nat = 2, W: nat = 8, Active: bool = true, D: Domain>(
            clk: in Clock<D>, rst: in Reset<D>, din: in UInt<W>, dout: out UInt<W>,
        ) {
            signal t: [N + 2] UInt<W>
            if Active {
                t[0] := zero<UInt<W>>()
                for i in 0..N {
                    place WordReg<W, D>(clk: clk, rst: rst, din: t[i + 1], dout: t[2 + i])
                }
                t[1] := din
            } else {
                t := zero<[N + 2] UInt<W>>()
            }
            dout := t[N + 1]
        }
        cell Top<D: Domain>(clk: in Clock<D>, rst: in Reset<D>, din: in UInt<5>, on: out UInt<5>, off: out UInt<5>) {
            place Shifted<1, 5, true, D>(clk: clk, rst: rst, din: din, dout: on)
            place Shifted<3, 5, false, D>(clk: clk, rst: rst, din: din, dout: off)
        }
    "#;
    let stimulus: Vec<_> = (0..32)
        .map(|din| {
            let rst = u32::from(din == 17);
            serde_json::json!({
                "drive": {"rst": rst, "din": din}, "clocks": ["clk"],
                "expect": {"on": if rst == 1 { 0 } else { din }, "off": 0}
            })
        })
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            reg clk = 0, rst;
            reg [4:0] din;
            wire [4:0] on, off;
            Top dut(.*);
            initial begin
                for (int n = 0; n < 32; n++) begin
                    rst = (n == 17);
                    din = n;
                    #1 clk = 1;
                    #1;
                    if (on !== (rst ? 0 : din) || off !== 0)
                        $fatal(1, "bad shifted word %d", n);
                    clk = 0;
                end
                $finish;
            end
        endmodule"#,
    );
    for seed in [
        "t[0] := zero<UInt<W>>()",
        "t[1] := din",
        "t := zero<[N + 2] UInt<W>>()",
    ] {
        packed::reject(&source.replace(seed, ""), "E_MIDDLE_UNDRIVEN_SIGNAL");
    }
    packed::reject(
        &source.replace("2 + i", "3 + i"),
        "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
    );
    packed::reject(
        &source.replace("2 + i", "1 + i"),
        "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER",
    );
    packed::reject(
        &source.replace("N + 1]", "N + 2]"),
        "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
    );
}

#[test]
fn offset_proofs_do_not_merge_instances_or_treat_runtime_indexes_as_constants() {
    let partial = r#"
        cell Local<N: nat = 4>(x: in Bit, y: out [N] [N + 1] Bit) {
            for i in 0..N {
                signal t: [N + 1] Bit
                t[0] := x
                t[i + 1] := x
                y[i] := t
            }
        }
    "#;
    packed::reject(partial, "E_MIDDLE_UNDRIVEN_SIGNAL");
    packed::reject(partial, "E_MIDDLE_UNDRIVEN_READ");
    packed::reject(
        r#"
        cell Runtime<N: nat = 4>(x: in [N + 1] Bit, j: in UInt<2>, y: out Bit) {
            y := x[j + 1]
        }
        "#,
        "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
    );
    packed::reject(
        r#"
        cell Overlap<N: nat = 4>(x: in Bit, y: out [N + 2] Bit) {
            for i in 0..N { y[i + 1] := x y[i + 2] := x }
        }
        "#,
        "E_MIDDLE_DUPLICATE_HARDWARE_DRIVER",
    );
}

#[test]
fn one_extra_lane_guarantees_a_first_bit_even_at_zero_depth() {
    let source = r#"
        cell Top<N: nat = 8>(x: in [N + 1] Bit) -> y: Bit { y := x[0] }
    "#;
    packed::verify(
        source,
        &[
            serde_json::json!({"drive": {"x": 0x100}, "expect": {"y": 0}}),
            serde_json::json!({"drive": {"x": 0x101}, "expect": {"y": 1}}),
        ],
        r#"module bench;
            reg [8:0] x;
            wire y, zero_depth;
            Top dut(.*);
            Top #(.N(0)) single(.x(x[0]), .y(zero_depth));
            initial begin
                for (int i = 0; i < 512; i++) begin
                    x = i;
                    #1;
                    if (y !== x[0] || zero_depth !== x[0]) $fatal(1, "bad first bit");
                end
                $finish;
            end
        endmodule"#,
    );
    let outside = "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS";
    packed::reject(&source.replace("[N + 1]", "[N]"), outside);
    packed::reject(&source.replace("x[0]", "x[1]"), outside);
}
