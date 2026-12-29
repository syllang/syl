#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use std::collections::BTreeMap;
use syl_sim::{GenerateScope, ParamValue, SimDesign};

#[test]
fn concrete_names_retain_generate_indices_and_selected_branches() {
    let output = fixture::compile(&[(
        "choices",
        r#"
cell Leaf(y: out Bit) { y := 1 }
cell Top<N: nat = 4, E: bool = true,>(y: out [N] Bit) {
    if E {
        let a = for i in 0..N { place Leaf(y: y[i]) }
    } else {
        let b = for j in 0..N { place Leaf(y: y[j]) }
    }
}
"#,
    )]);
    let hw = output.hwir().unwrap();
    for (branch, array) in [(true, "a"), (false, "b")] {
        let parameters = BTreeMap::from([
            ("E".into(), ParamValue::Bool(branch)),
            ("N".into(), ParamValue::Nat(3)),
        ]);
        let (design, bindings) =
            SimDesign::from_hwir_with_bindings(hw, "Top", &parameters).unwrap();
        assert_eq!(bindings.instances.len(), design.instances.len());
        assert_eq!(bindings.signals.len(), design.signals.len());
        assert_eq!(bindings.instances[0].name, "Top");
        assert_eq!(bindings.instances.len(), 4);
        for (i, child) in design.instances[1..].iter().enumerate() {
            let id = child.source.instance;
            let place = &bindings.instances[id.0];
            assert!(child.source.path.ends_with(&format!(".{array}[{i}]")));
            assert!(place.name.ends_with("_inst"));
            let [
                GenerateScope::Conditional { then_branch, .. },
                GenerateScope::Iteration { index, .. },
            ] = place.scopes.as_slice()
            else {
                panic!("unexpected scopes {place:?}");
            };
            assert_eq!(*then_branch, branch);
            assert_eq!(*index, i as u64);
            let port = &bindings.signals[child.ports[0].signal.0];
            assert_eq!(port.name, "y");
            assert!(port.scopes.is_empty());
        }
    }
}

#[test]
fn physical_port_and_local_bindings_leave_native_source_paths_unchanged() {
    let output = fixture::compile(&[
        (
            "std.stream",
            include_str!("../../../examples/std/stream.syl"),
        ),
        (
            "lane_array",
            include_str!("../../../examples/mvp/lane_array.syl"),
        ),
    ]);
    let hw = output.hwir().unwrap();
    let ordinary = SimDesign::from_hwir(hw, "LaneArray", &Default::default()).unwrap();
    let (design, bindings) =
        SimDesign::from_hwir_with_bindings(hw, "LaneArray", &Default::default()).unwrap();
    assert_eq!(bindings.signals.len(), design.signals.len());
    assert_eq!(bindings.instances.len(), design.instances.len());
    assert_eq!(ordinary.signals.len(), design.signals.len());
    for (a, b) in ordinary.signals.iter().zip(&design.signals) {
        assert_eq!(a.source.path, b.source.path);
        assert_eq!(a.source.span(), b.source.span());
    }
    for instance in &design.instances {
        for port in &instance.ports {
            assert_eq!(bindings.signals[port.signal.0].name, port.name);
        }
    }
    let local = design
        .signals
        .iter()
        .position(|s| s.source.path == "LaneArray.lanes[2].payload")
        .unwrap();
    assert_eq!(bindings.signals[local].name, "payload");
    let owner = design.signals[local].source.instance;
    assert!(matches!(
        bindings.instances[owner.0].scopes.as_slice(),
        [GenerateScope::Iteration { index: 2, .. }]
    ));
}
