#[path = "../examples/fixtures/compile_test.rs"]
mod fixture;

use syl_sim::{
    SimDesign,
    live::{MemoryPaths, SignalPaths},
};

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

#[test]
fn a_short_top_also_accepts_the_canonical_instance_path() {
    let output = fixture::compile(&[(
        "units.dut_test",
        "cell Pipe(x:in Bit)->y:Bit { signal inner:Bit := x y:=inner }",
    )]);
    let design = SimDesign::lower(&output, "Pipe", &Default::default()).unwrap();
    let paths = SignalPaths::new(&design);
    let signal = paths.resolve("inner").unwrap();
    assert_eq!(paths.resolve("Pipe.inner").unwrap(), signal);
    assert_eq!(paths.resolve("units.dut_test.Pipe.inner").unwrap(), signal);
    for unknown in [
        "dut_test.Pipe.inner",
        "units.dut_test.inner",
        "units.dut_test.Pipe.Pipe.inner",
    ] {
        assert!(paths.resolve(unknown).is_err(), "{unknown}");
    }
}

#[test]
fn canonical_root_cannot_shadow_an_identically_spelled_relative_path() {
    let output = fixture::compile(&[(
        "shadow_test",
        "cell Leaf(x:in Bit)->y:Bit { mem bank:[1]Bit=[0] signal inner:Bit := not x y:=inner }
         cell Middle(x:in Bit)->y:Bit { let Pipe=place Leaf(x:x) y:=Pipe }
         cell Pipe(x:in Bit)->y:Bit {
            mem bank:[1]Bit=[1]
            signal inner:Bit := x
            let shadow_test=place Middle(x:inner)
            y:=shadow_test
         }",
    )]);
    for top in ["Pipe", "shadow_test.Pipe"] {
        let design = SimDesign::lower(&output, top, &Default::default()).unwrap();
        let paths = SignalPaths::new(&design);
        let memories = MemoryPaths::new(&design);
        assert_ne!(
            paths.resolve("inner").unwrap(),
            paths
                .resolve(&format!("{top}.shadow_test.Pipe.inner"))
                .unwrap()
        );
        assert!(
            paths
                .resolve("shadow_test.Pipe.inner")
                .unwrap_err()
                .contains("ambiguous")
        );
        assert_ne!(
            memories.resolve("bank").unwrap(),
            memories
                .resolve(&format!("{top}.shadow_test.Pipe.bank"))
                .unwrap()
        );
        assert!(
            memories
                .resolve("shadow_test.Pipe.bank")
                .unwrap_err()
                .contains("ambiguous")
        );
    }
}
