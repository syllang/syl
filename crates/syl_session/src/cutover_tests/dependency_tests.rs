//! Check which edits invalidate declaration consumers and transitive hardware dependencies.

use std::fs;

use super::{PairFixture, TempTree, read_owner_through_navigation, uri_for_module};
use crate::{AnalysisHost, CancellationToken, ProjectConfig};

#[test]
fn body_only_edit_reuses_declaration_consumers() {
    let fixture = PairFixture::new(
        "fn helper() -> nat { return 1 }\n",
        "use lib.helper\ncell Top(y: out Bit) {\n    let n = helper()\n    y := 1\n}\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let declarations = older.execution_count("declaration_contract(");
    let signatures = older.execution_count("symbol_signature(");
    assert!(owners >= 1, "hover must execute the owner query");
    assert!(
        declarations >= 1,
        "the owner must read the imported declaration"
    );
    assert!(
        signatures >= 1,
        "owner lowering must read the imported declaration signature"
    );
    let lib_uri = uri_for_module(&older, fixture.lib_name);
    let source_id = older.file_by_uri(&lib_uri).expect("lib file").source_id();
    let old_text = older.input_text(lib_uri.as_str()).expect("old lib text");
    let parsed = older.execution_count("parsed_file(");
    let contracts = older.execution_count("file_contracts(");
    let owner_hirs = older.execution_count("owner_hir(");
    let ide_hir = older.execution_count("ide_unit_hir(");
    let ide_tir = older.execution_count("ide_unit_tir(");

    fixture.write_lib("fn helper() -> nat { return 2 }\n");
    let newer = host.snapshot().expect("body edit snapshot");
    let app_uri = uri_for_module(&newer, "app");
    read_owner_through_navigation(&newer, "app");
    let staged = newer
        .package_stage_diagnostics_with_token(&app_uri, &CancellationToken::new())
        .expect("IDE diagnostics")
        .expect("app package stages");
    assert!(staged.elaboration().is_empty());
    assert_eq!(newer.execution_count("workspace_elaboration("), 0);
    assert_eq!(newer.execution_count("unit_elaboration("), 0);
    assert_eq!(newer.execution_count("hardware_contract("), 0);
    assert_eq!(newer.execution_count("owner_tir("), owners);
    assert_eq!(newer.execution_count("owner_hir("), owner_hirs);
    assert_eq!(newer.execution_count("declaration_contract("), declarations);
    assert_eq!(newer.execution_count("ide_unit_hir("), ide_hir);
    assert_eq!(newer.execution_count("ide_unit_tir("), ide_tir);
    assert_eq!(newer.execution_count("parsed_file("), parsed + 1);
    assert_eq!(newer.execution_count("file_contracts("), contracts + 1);
    assert_eq!(older.execution_count("owner_tir("), owners);
    assert!(newer.execution_count("file_item_index(") >= 1);
    let _ = newer.hir_analysis();
    let cli_tir = newer.tir_analysis();
    assert!(cli_tir.is_some(), "CLI typecheck returns owner TIR");
    assert_eq!(newer.execution_count("workspace_elaboration("), 0);
    assert_eq!(newer.execution_count("unit_elaboration("), 0);
    assert_eq!(newer.execution_count("hardware_contract("), 0);
    assert!(newer.execution_count("declaration_contract(") >= declarations);
    assert!(newer.execution_count("parsed_file(") > parsed);
    assert!(newer.execution_count("workspace_hir(") >= 1);
    assert!(newer.execution_count("owner_hir(") > owner_hirs);
    assert!(newer.execution_count("owner_tir(") > owners);
    assert_eq!(
        older.input_text(lib_uri.as_str()).as_deref(),
        Some(old_text.as_str())
    );
    assert!(
        older
            .source_map()
            .file(source_id)
            .expect("old source")
            .text()
            .contains("return 1")
    );
    assert!(
        newer
            .input_text(lib_uri.as_str())
            .expect("new lib text")
            .contains("return 2")
    );
}

#[test]
fn signature_edit_recomputes_declaration_consumers() {
    let fixture = PairFixture::new(
        "fn helper() -> nat { return 1 }\n",
        "use lib.helper\ncell Top(y: out Bit) {\n    let n = helper()\n    y := 1\n}\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let declarations = older.execution_count("declaration_contract(");
    assert!(owners >= 1);
    assert!(declarations >= 1);
    let lib_uri = uri_for_module(&older, fixture.lib_name);

    fixture.write_lib("fn helper(x: nat) -> nat { return 1 }\n");
    let newer = host.snapshot().expect("signature edit snapshot");
    read_owner_through_navigation(&newer, "app");
    assert!(newer.execution_count("owner_tir(") > owners);
    assert!(newer.execution_count("declaration_contract(") > declarations);
    assert!(
        older
            .input_text(lib_uri.as_str())
            .expect("old signature")
            .contains("fn helper()")
    );
    assert!(
        newer
            .input_text(lib_uri.as_str())
            .expect("new signature")
            .contains("fn helper(x: nat)")
    );
}

#[test]
fn storage_edit_recomputes_hardware_fact_only() {
    let fixture = PairFixture::new(
        "cell Buf(y: out Bit) { y := 1 }\n",
        "use buf.Buf\ncell Top(y: out Bit) { y := 1 }\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial snapshot");
    read_owner_through_navigation(&older, "app");
    let _ = older.semantic_diagnostics();
    let owners = older.execution_count("owner_tir(");
    let hardware = older.execution_count("hardware_contract(");
    let declarations = older.execution_count("declaration_contract(");
    assert!(owners >= 1, "hover must execute the owner query");
    assert!(
        hardware >= 1,
        "package diagnostics must read the hardware fact"
    );
    assert!(declarations >= 1);
    let lib_uri = uri_for_module(&older, fixture.lib_name);

    fixture.write_lib("cell Buf(y: out Bit) { reg x: Bit; y := x }\n");
    let newer = host.snapshot().expect("storage edit snapshot");
    read_owner_through_navigation(&newer, "app");
    let _ = newer.semantic_diagnostics();
    assert!(newer.execution_count("owner_tir(") > owners);
    assert!(newer.execution_count("owner_tir(") < owners.saturating_add(4));
    assert_eq!(newer.execution_count("declaration_contract("), declarations);
    assert!(newer.execution_count("hardware_contract(") > hardware);
    assert!(
        older
            .input_text(lib_uri.as_str())
            .expect("old body")
            .contains("y := 1")
    );
    assert!(
        newer
            .input_text(lib_uri.as_str())
            .expect("stored body")
            .contains("reg x")
    );
}

#[test]
fn transitive_signature_edit_recomputes_the_importing_owner() {
    let root = TempTree::new();
    fs::write(root.path.join("c.syl"), "const W: nat = 4\n").unwrap();
    fs::write(
        root.path.join("b.syl"),
        "use c.W\nfn helper(x: UInt<W>) -> UInt<W> { return x }\n",
    )
    .unwrap();
    fs::write(
        root.path.join("a.syl"),
        "use b.helper\ncell Top(y: out Bit) {\n    let n = helper(0)\n    y := 1\n}\n",
    )
    .unwrap();
    let mut host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(root.path.clone()));
    host.set_roots(vec![root.path.join("a.syl")]);
    let older = host.snapshot().expect("transitive snapshot");
    assert!(older.files().len() >= 3, "transitive import loads c");
    read_owner_through_navigation(&older, "a");
    let owners = older.execution_count("owner_tir(");
    let signatures = older.execution_count("symbol_signature(");
    assert!(owners >= 1);
    assert!(
        signatures >= 3,
        "owner lowering must read the transitive declaration signatures"
    );
    let const_uri = uri_for_module(&older, "c");

    fs::write(root.path.join("c.syl"), "const W: nat = 8\n").unwrap();
    let newer = host.snapshot().expect("const edit snapshot");
    read_owner_through_navigation(&newer, "a");
    assert!(newer.execution_count("owner_tir(") > owners);
    assert!(newer.execution_count("symbol_signature(") > signatures);
    assert!(
        older
            .input_text(const_uri.as_str())
            .expect("old const")
            .contains("nat = 4")
    );
    assert!(
        newer
            .input_text(const_uri.as_str())
            .expect("new const")
            .contains("nat = 8")
    );
}

#[test]
fn typed_global_constant_tracks_the_body_of_its_natural_function() {
    let fixture = PairFixture::new(
        "fn diff(n:nat)->nat { return n-3 }\n",
        "use lib.diff\nconst K:SInt<8> = diff(1)-2\ncell Top()->q:SInt<8>{q:=K}\n",
    );
    let mut host = fixture.host();
    let before = host.snapshot().unwrap();
    let diagnostics = before.semantic_diagnostics();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    fixture.write_lib("fn diff(n:nat)->nat { return n+129 }\n");
    let after = host.snapshot().unwrap();
    let diagnostics = after.semantic_diagnostics();
    assert!(
        diagnostics.iter().any(
            |d| d.code.as_deref() == Some("E_MIDDLE_LITERAL_OUT_OF_RANGE")
                && d.message.contains("literal 128 out of range")
        ),
        "{diagnostics:?}"
    );
    assert!(before.semantic_diagnostics().is_empty());

    fixture.write_lib("fn diff(n:nat)->nat { return n<<64 }\n");
    let invalid = host.snapshot().unwrap();
    let diagnostics = invalid.semantic_diagnostics();
    let [error] = diagnostics.as_slice() else {
        panic!("{diagnostics:?}");
    };
    assert_eq!(error.code.as_deref(), Some("E_MIDDLE_INVALID_CONST_BINARY"));
    assert_ne!(error.span.source, error.related[0].span.source);

    fixture.write_lib("fn diff(n:nat)->nat { return n+128 }\n");
    assert!(host.snapshot().unwrap().semantic_diagnostics().is_empty());
}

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
        r#"use lib.minimum
cell Top() { for lane in 3..minimum() { compile_error("too small") } }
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
