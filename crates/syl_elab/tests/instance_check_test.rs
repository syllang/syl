mod support;

use support::MiddleCompiler;
use syl_elab::{
    ElaborationOutput,
    specialization::{Bindings, ParamValue},
};
use syl_span::SourceId;
use syl_syntax::SourceParser;

fn output(source: &str) -> ElaborationOutput {
    let file = SourceParser::new_in(source, SourceId::new(17))
        .parse_file()
        .unwrap();
    MiddleCompiler::new().output_files(&[file]).unwrap()
}

const DESIGN: &str = "
cell Leaf<K: nat = 3>(q: inout [pow2(K)] Bit, d: in Bit) { q[7] := d }
cell Top<N: nat = 2, M: nat = N + 1>(q: inout [pow2(M)] Bit, d: in Bit) {
    place Leaf<M>(q: q, d: d)
}";

#[test]
fn validate_selected_root_and_descendant_at_actual_width() {
    let design = output(DESIGN);
    assert!(design.hwir().is_some(), "{:?}", design.diagnostics());
    for (entry, param, value) in [("Leaf", "K", 2), ("Top", "N", 1)] {
        design.check_instance(entry, &Bindings::new()).unwrap();
        let overrides = Bindings::from([(param.into(), ParamValue::Nat(value))]);
        let error = design.check_instance(entry, &overrides).unwrap_err();
        assert_eq!(
            error.code.as_deref(),
            Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS")
        );
        assert!(error.message.contains("4 bits"), "{error:?}");
        assert_eq!(error.span.source, SourceId::new(17));
        assert_eq!(error.related.is_empty(), entry == "Leaf");
        design.check_instance(entry, &Bindings::new()).unwrap();
    }
}

#[test]
fn incomplete_output_unknown_top_and_wrong_arguments_cannot_pass() {
    let design = output(DESIGN);
    assert!(design.check_instance("Missing", &Bindings::new()).is_err());
    for (key, value) in [("K", ParamValue::Bool(true)), ("typo", ParamValue::Nat(3))] {
        let params = Bindings::from([(key.into(), value)]);
        assert!(design.check_instance("Leaf", &params).is_err());
    }
    let incomplete = output("cell Leaf(q: inout [4] Bit, d: in Bit) { q[7] := d }");
    assert!(incomplete.hwir().is_none());
    assert!(incomplete.check_instance("Leaf", &Bindings::new()).is_err());
}

#[test]
fn a_required_width_has_no_placeholder_value_during_validation() {
    let source = "cell Leaf<K: nat>(q: inout [pow2(K)] Bit, d: in Bit) { q[7] := d }";
    let design = output(source);
    assert!(design.hwir().is_some(), "{:?}", design.diagnostics());
    let checked =
        |k| design.check_instance("Leaf", &Bindings::from([("K".into(), ParamValue::Nat(k))]));
    checked(3).unwrap();
    assert_eq!(
        checked(2).unwrap_err().code.as_deref(),
        Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS")
    );
    assert!(design.check_instance("Leaf", &Bindings::new()).is_err());
    let placed = output(&format!(
        "{source}
        cell Top(q: inout [4] Bit, d: in Bit) {{ place Leaf<2>(q:q,d:d) }}"
    ));
    assert!(placed.hwir().is_none());
    assert_eq!(
        placed.diagnostics()[0].code.as_deref(),
        Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS")
    );
}

#[test]
fn a_suspect_guard_is_pending_only_when_the_projection_needs_a_proof() {
    let design = output(
        "cell Drive<K: nat = 3, C: nat = 2>(q: inout [pow2(K)] Bit, d: in Bit) {
        for i in 0..C { if i % 50021 == 1024 { q[7] := d } }
    }",
    );
    let checked = |k, c| {
        design.check_instance(
            "Drive",
            &Bindings::from([
                ("K".into(), ParamValue::Nat(k)),
                ("C".into(), ParamValue::Nat(c)),
            ]),
        )
    };
    checked(3, 50_000).unwrap();
    checked(2, 100).unwrap();
    let pending = checked(2, 50_000).unwrap_err();
    assert_eq!(pending.code.as_deref(), Some("E_MIDDLE_BOUNDS_UNRESOLVED"));
    assert!(pending.message.contains("iteration budget"), "{pending:?}");
    assert!(pending.message.contains("K=2"));
    assert!(pending.message.contains("i=?"));
}

#[test]
fn an_invalid_root_default_is_reported_once() {
    let design = output("cell Leaf<K: nat = 2>(x: in [pow2(K)] Bit, y: out Bit) { y := x[7] }");
    assert_eq!(
        design
            .diagnostics()
            .iter()
            .filter(|d| d.code.as_deref() == Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"))
            .count(),
        1
    );
}
