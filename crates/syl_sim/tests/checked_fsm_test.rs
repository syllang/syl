#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;
#[path = "fixtures/rtl_test.rs"]
mod rtl;

use std::fmt::Write;
use syl_emit::SystemVerilogBackend;
use syl_sim::{SimDesign, Simulator, Value};

const EXAMPLE: &str = include_str!("../../../examples/mvp/job_controller.syl");

#[derive(Clone, Copy)]
enum State {
    Idle = 1,
    Busy = 2,
    Done = 4,
}

fn step(state: State, pins: u64) -> State {
    let (start, finish, accept) = (pins & 1 != 0, pins & 2 != 0, pins & 4 != 0);
    if pins & (8 | 16) != 0 {
        return State::Idle;
    }
    match state {
        State::Idle if start => State::Busy,
        State::Busy if finish => State::Done,
        State::Done if accept => State::Idle,
        _ => state,
    }
}

#[test]
fn one_hot_job_controller_covers_every_legal_state_and_input_combination() {
    let checked = fixture::compile(&[("controller", EXAMPLE)]);
    let design = SimDesign::lower(&checked, "JobController", &Default::default()).unwrap();
    let mut sim = Simulator::new(&design);
    let mut bench = r#"
module bench;
    reg clk=0, rst, start, finish, accept, cancel;
    wire [2:0] status;
    JobController dut (.*);
    initial begin
"#
    .to_string();
    let mut state = State::Idle;
    let mut drive = |pins: u64| {
        for (bit, name) in ["start", "finish", "accept", "cancel", "rst"]
            .iter()
            .enumerate()
        {
            sim.drive_named(name, Value::from_u64(1, (pins >> bit) & 1))
                .unwrap();
        }
        sim.tick("clk").unwrap();
        state = step(state, pins);
        let expected = state as u64;
        assert_eq!(
            sim.read_named("status").unwrap().as_u64(),
            Some(expected),
            "inputs {pins:b}"
        );
        writeln!(bench, "{{rst,cancel,accept,finish,start}}=5'd{pins}; #5 clk=1; #1 if (status!==3'd{expected}) $fatal; #4 clk=0;").unwrap();
    };
    for prefix in [&[16_u64][..], &[16, 1], &[16, 1, 2]] {
        for pins in 0..32 {
            for &setup in prefix {
                drive(setup);
            }
            drive(pins);
        }
    }
    // Force each unused one-hot encoding, so an accidental hold in the
    // recovery arm cannot hide behind a valid reset-only simulation.
    for invalid in [0, 3, 5, 6, 7] {
        writeln!(bench, "{{rst,cancel,accept,finish,start}}=5'b00111; dut.phase=3'd{invalid}; #1 if (status!==3'd{invalid}) $fatal; #4 clk=1; #1 if (status!==3'd1) $fatal; #4 clk=0;").unwrap();
    }
    bench.push_str("$display(\"PASS\"); $finish; end endmodule\n");
    let backend = SystemVerilogBackend::new();
    let sv = backend.emit(checked.hwir().unwrap()).unwrap();
    let plain = EXAMPLE.replace("@fsm(phase)", "");
    let unchecked = fixture::compile(&[("controller", &plain)]);
    assert_eq!(sv, backend.emit(unchecked.hwir().unwrap()).unwrap());
    rtl::replay(&sv, &bench);
}
