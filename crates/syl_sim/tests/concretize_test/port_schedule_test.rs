use super::*;
use syl_elab::ElaborationOutput;

fn pick(width: u32, actual: &str, bit: u32) -> ElaborationOutput {
    let source = format!(
        "cell Pick(i: in UInt<{width}>) -> o: Bit {{ o := i[{bit}] }}
         cell Top(i: in Bit, mask: in UInt<2>) -> o: Bit {{
             signal a: UInt<2>
             let p = place Pick(i: {actual})
             a[0] := i
             a[1] := p
             o := a[1]
         }}"
    );
    elaborate(&[("slice", &source)])
}

fn position(design: &SimDesign, path: &str, bit: Option<u32>) -> usize {
    let selectors: Vec<_> = bit
        .map(|bit| Selector::Slice {
            low: bit,
            high: bit,
        })
        .into_iter()
        .collect();
    design
        .comb_eval_order
        .iter()
        .position(|id| {
            let target = &design.comb[id.0].target;
            design.signal(target.signal).source.path == path && target.selectors == selectors
        })
        .unwrap_or_else(|| panic!("missing write to {path} at {bit:?}"))
}

fn check_bit_read(design: &SimDesign, expr: &SimExpr, path: &str, bit: u32) {
    let SimExpr::Read(t) = expr else {
        panic!("expected a read of {path}[{bit}], found {expr:?}")
    };
    assert_eq!(design.signal(t.signal).source.path, path);
    assert_eq!(
        t.selectors,
        [Selector::Slice {
            low: bit,
            high: bit
        }]
    );
}

#[test]
fn port_slices_schedule_low_bits_before_feedback_and_report_real_cycles() {
    for (width, actual, op) in [
        (2, "a", None),
        (2, "a and mask", Some(HwBinaryOp::BitAnd)),
        (2, "a or mask", Some(HwBinaryOp::BitOr)),
        (2, "a xor mask", Some(HwBinaryOp::BitXor)),
    ] {
        let d = SimDesign::lower(&pick(width, actual, 0), "Top", &BTreeMap::new()).unwrap();
        let input_low = position(&d, "Top.p.i", Some(0));
        let input_high = position(&d, "Top.p.i", Some(1));
        let low = position(&d, "Top.a", Some(0));
        let child_output = position(&d, "Top.p.o", None);
        let child_result = position(&d, "Top.p", None);
        let high = position(&d, "Top.a", Some(1));
        assert!(low < input_low && input_low < child_output && child_output < child_result);
        assert!(child_result < high && high < position(&d, "Top.o", None) && high < input_high);
        for (step, bit) in [(input_low, 0), (input_high, 1)] {
            let value = &d.comb[d.comb_eval_order[step].0].value;
            if let Some(expected) = op {
                let SimExpr::Binary { op, left, right } = value else {
                    panic!("expected {expected:?}")
                };
                assert_eq!(*op, expected);
                check_bit_read(&d, left, "Top.a", bit);
                check_bit_read(&d, right, "Top.mask", bit);
            } else {
                check_bit_read(&d, value, "Top.a", bit);
            }
        }
        let out = pick(width, actual, 1);
        assert!(
            out.diagnostics()
                .iter()
                .any(|d| d.code.as_deref() == Some("E_MIDDLE_COMBINATIONAL_CYCLE")),
            "{actual} {:?}",
            out.diagnostics()
        );
    }
}

#[test]
fn explicit_slice_on_port_reads_only_the_low_bit() {
    let d = SimDesign::lower(&pick(1, "a[0:0]", 0), "Top", &BTreeMap::new()).unwrap();
    let input = position(&d, "Top.p.i", None);
    check_bit_read(&d, &d.comb[d.comb_eval_order[input].0].value, "Top.a", 0);
    assert!(position(&d, "Top.a", Some(0)) < input);
    assert!(input < position(&d, "Top.p.o", None));
    assert!(position(&d, "Top.p", None) < position(&d, "Top.a", Some(1)));
}
