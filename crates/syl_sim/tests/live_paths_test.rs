#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use syl_sim::{SimDesign, live::SignalPaths};

#[test]
fn only_top_ports_and_exact_concrete_paths_resolve() {
    let output = fixture::compile(&[(
        "nested",
        "cell Leaf(y:out Bit) { signal local:Bit := 1 y := local }
         cell Top<N:nat=2>(y:out [N]Bit) {
             let lanes = for i in 0..N { place Leaf(y:y[i]) }
         }",
    )]);
    let mut design = SimDesign::lower(&output, "nested.Top", &Default::default()).unwrap();
    let paths = SignalPaths::new(&design);
    let top = paths.resolve("y").unwrap();
    assert_eq!(paths.resolve("nested.Top.y").unwrap(), top);
    let a = paths.resolve("nested.Top.lanes[0].local").unwrap();
    let b = paths.resolve("nested.Top.lanes[1].local").unwrap();
    assert_ne!(a, b);
    assert_eq!(paths.resolve("lanes[0].local").unwrap(), a);
    assert_ne!(paths.resolve("nested.Top.lanes[0].y").unwrap(), top);
    for unknown in ["", "local", "Top.y", "nested.Top.lanes[2].local"] {
        assert!(paths.resolve(unknown).is_err(), "{unknown}");
    }
    design.signals[b.0].source.path = design.signals[a.0].source.path.clone();
    assert!(
        SignalPaths::new(&design)
            .resolve("nested.Top.lanes[0].local")
            .unwrap_err()
            .contains("ambiguous")
    );
}
