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
