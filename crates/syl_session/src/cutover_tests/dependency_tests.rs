//! Check which transitive edits invalidate guards, defaults and observer capabilities.

use super::PairFixture;

#[test]
fn generic_default_tracks_an_imported_divisor_function_body() {
    let fixture = PairFixture::new(
        "fn divisor() -> nat { return 2 }\n",
        "use lib.divisor\ncell Top<W:nat = pow2(7) / divisor()>() {}\n",
    );
    let mut host = fixture.host();
    let before = host.snapshot().unwrap();
    assert!(before.semantic_diagnostics().is_empty());

    fixture.write_lib("fn divisor() -> nat { return 0 }\n");
    let after = host.snapshot().unwrap();
    let diagnostics = after.semantic_diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("E_MIDDLE_INVALID_CONST_BINARY")),
        "{diagnostics:?}"
    );
    assert!(before.semantic_diagnostics().is_empty());

    fixture.write_lib("fn divisor() -> nat { return 4 }\n");
    assert!(host.snapshot().unwrap().semantic_diagnostics().is_empty());
}

#[test]
fn an_observer_cannot_hide_an_extern_behind_an_edited_transitive_body() {
    let library = |leaf: &str| {
        format!(
            r#"
        interface Bus<T> {{ value: T ready: Bit
            view sink {{ in value out ready }}
            view read {{ in value in ready }}
        }}
        extern cell Opaque(x:in Bit)
        cell Leaf(x:in Bit) {{ {leaf} }}
        cell Forward(x:in Bit) {{ place Leaf(x:x) }}
        map fire<T>(this s:Bus<T>.read) -> Bit = s.ready
        cell Watch(s:in Bus<Bit>.read) {{ inplace Forward(x:s.fire()) }}
    "#
        )
    };
    let fixture = PairFixture::new(
        &library(""),
        r#"
            use lib.Bus
            use lib.Watch
            cell Top(bus:in Bus<Bit>.sink) {
                bus.ready := 1
                place Watch(s:bus)
            }
        "#,
    );
    let mut host = fixture.host();
    let original = host.snapshot().unwrap();
    assert!(
        original.semantic_diagnostics().is_empty(),
        "{:?}",
        original.semantic_diagnostics()
    );
    fixture.write_lib(&library("place Opaque(x:x)"));
    let changed = host.snapshot().unwrap();
    let reports = changed.semantic_diagnostics();
    assert!(
        reports
            .iter()
            .any(|d| d.code.as_deref() == Some("E_MIDDLE_NOT_READABLE")
                && d.message.contains("bus.ready")),
        "{reports:?}"
    );
    fixture.write_lib(&library("signal unused:Bit := x"));
    let repaired = host.snapshot().unwrap();
    assert!(
        repaired.semantic_diagnostics().is_empty(),
        "{:?}",
        repaired.semantic_diagnostics()
    );
    assert!(original.semantic_diagnostics().is_empty());
    assert_eq!(changed.semantic_diagnostics().len(), reports.len());
}

#[test]
fn static_guard_tracks_imported_predicates_without_a_local_const() {
    let lib =
        "fn minimum() -> nat { return 3 }\nfn too_small(n: nat) -> bool { return n < minimum() }\n";
    for app in [
        r#"use lib.too_small
cell Top() { if too_small(3) { compile_error("too small") } }
"#,
        r#"use lib.too_small
cell Guard<N:nat>() { if too_small(N) { compile_error("too small") } }
cell Wrap<N:nat>() { inplace Guard<N>() }
cell Top() { place Wrap<3>() }
"#,
    ] {
        let fixture = PairFixture::new(lib, app);
        let mut host = fixture.host();
        let good = host.snapshot().unwrap();
        assert!(
            good.semantic_diagnostics().is_empty(),
            "{:?}",
            good.semantic_diagnostics()
        );
        fixture.write_lib(&lib.replace("return 3", "return 4"));
        let bad = host.snapshot().unwrap();
        let diagnostics = bad.semantic_diagnostics();
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some("E_MIDDLE_COMPILE_ERROR")
                    && d.message.contains("too small")),
            "{diagnostics:?}"
        );
        fixture.write_lib(lib);
        assert!(host.snapshot().unwrap().semantic_diagnostics().is_empty());
        assert!(good.semantic_diagnostics().is_empty());
        assert_eq!(bad.semantic_diagnostics(), diagnostics);
    }
}
