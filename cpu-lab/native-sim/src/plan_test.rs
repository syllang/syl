use super::*;

#[test]
fn baseline_and_measurement_are_independent() {
    let base = Plan::parse("full", "", false).unwrap();
    assert!(base.flags.is_empty());
    assert!(!base.options.count_arithmetic);
    assert_eq!(base.request_plan, "full");
    let measured = Plan::parse("requests", "", true).unwrap();
    assert!(measured.flags.is_empty());
    assert!(measured.options.count_arithmetic);
    assert_eq!(measured.request_plan, "static");
}

#[test]
fn accepts_combinations_in_any_order_and_rejects_invalid_flags() {
    let plan = Plan::parse("requests", "bits,dedup,lazy,sparse,writeback", false).unwrap();
    assert_eq!(plan.flags.len(), 5);
    assert_eq!(plan.request_plan, "sparse-shared");
    assert!(
        plan.options.bits
            && plan.options.dedup
            && plan.options.lazy
            && plan.options.sparse
            && plan.options.writeback
    );
    for invalid in ["bits", "lazy,lazy", "sparse,", "sparse, bits", "oops"] {
        assert!(Plan::parse("full", invalid, false).is_err());
    }
    assert!(Plan::parse("auto", "", false).is_err());
}

#[test]
fn reuse_needs_a_static_requests_phase() {
    let plan = Plan::parse("requests", "reuse,lazy", false).unwrap();
    assert!(plan.options.reuse);
    assert_eq!(plan.request_plan, "reuse");
    assert!(Plan::parse("full", "reuse", false).is_err());
    assert!(Plan::parse("requests", "reuse,sparse", false).is_err());
}
