//! Owner-grain reuse: multi-decl aggregates, unused signatures, and import cycles.

use std::fs;

use super::{PairFixture, TempTree, read_owner_through_navigation, span_covering, uri_for_module};
use crate::{AnalysisHost, CancellationToken, ProjectConfig};

#[test]
fn two_local_decls_recompute_only_the_edited_owner() {
    let dir = TempTree::new();
    let path = dir.path.join("pair.syl");
    fs::write(
        &path,
        "cell Alpha(y: out Bit) { y := 1 }\ncell Beta(z: out Bit) { z := 0 }\n",
    )
    .unwrap();
    let mut host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(dir.path.clone()));
    host.set_roots(vec![path.clone()]);
    let older = host.snapshot().expect("older snapshot");
    let uri = uri_for_module(&older, "pair");
    read_owner_through_navigation(&older, "pair");
    let owner_tir = older.execution_count("owner_tir(");
    let owner_hir = older.execution_count("owner_hir(");
    assert!(owner_tir >= 2, "each local declaration is an owner");
    let old_text = older.input_text(uri.as_str()).expect("old text");

    fs::write(
        &path,
        "cell Alpha(y: out Bit) { y := 1 }\ncell Beta(z: out Bit) { z := 3 }\n",
    )
    .unwrap();
    let newer = host.snapshot().expect("edited snapshot");
    read_owner_through_navigation(&newer, "pair");
    assert_eq!(newer.execution_count("owner_tir("), owner_tir + 1);
    assert_eq!(newer.execution_count("owner_hir("), owner_hir + 1);
    assert_eq!(
        older.input_text(uri.as_str()).as_deref(),
        Some(old_text.as_str())
    );
    assert!(older.input_text(uri.as_str()).unwrap().contains("z := 0"));

    let token = CancellationToken::new();
    let hir = newer
        .hir_analysis_for_uri_with_token(&uri, &token)
        .expect("hir query")
        .expect("pair hir");
    let tir = newer
        .tir_analysis_for_uri_with_token(&uri, &token)
        .expect("tir query")
        .expect("pair tir");
    assert!(
        hir.definition_at(span_covering(&newer, &uri, "Alpha"))
            .is_some()
    );
    assert!(
        hir.definition_at(span_covering(&newer, &uri, "Beta"))
            .is_some()
    );
    assert!(tir.hover_at(span_covering(&newer, &uri, "1")).is_some());
    assert!(tir.hover_at(span_covering(&newer, &uri, "3")).is_some());
    let staged = newer
        .package_stage_diagnostics_with_token(&uri, &token)
        .expect("stages")
        .expect("pair stages");
    let codes = staged
        .hir()
        .iter()
        .chain(staged.tir())
        .filter_map(|diagnostic| diagnostic.code.as_deref())
        .collect::<Vec<_>>();
    assert!(
        !codes.contains(&"E_MIDDLE_DUPLICATE_FN"),
        "aggregate keeps one def per symbol: {codes:?}"
    );
}

#[test]
fn unused_signature_edit_reuses_the_importing_owner() {
    let fixture = PairFixture::new(
        "fn helper() -> nat { return 1 }\nfn unused() -> nat { return 0 }\n",
        "use lib.helper\ncell Top(y: out Bit) {\n    let n = helper()\n    y := 1\n}\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    assert!(owners >= 1, "hover must execute the importing owner");
    let lib_uri = uri_for_module(&older, fixture.lib_name);
    let old_text = older.input_text(lib_uri.as_str()).expect("old lib text");

    fixture.write_lib("fn helper() -> nat { return 1 }\nfn unused(x: nat) -> nat { return 0 }\n");
    let newer = host.snapshot().expect("unused signature snapshot");
    read_owner_through_navigation(&newer, "app");
    assert_eq!(newer.execution_count("owner_tir("), owners);
    assert_eq!(
        older.input_text(lib_uri.as_str()).as_deref(),
        Some(old_text.as_str())
    );
    assert!(
        newer
            .input_text(lib_uri.as_str())
            .expect("new lib text")
            .contains("fn unused(x: nat)")
    );
}

#[test]
fn signature_closure_ignores_unnamed_items() {
    let original = "\
struct Point { data: Bit }
fn helper(p: Point) -> Point { return p }
const WIDTH: nat = 1
struct Unused { data: Bit }
use other.unused_name
";
    let fixture = PairFixture::new(
        original,
        "use lib.Point\nuse lib.helper\nfn run(p: Point) -> Point { return helper(p: p) }\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let uri = uri_for_module(&older, "app");
    let token = CancellationToken::new();
    let codes = stage_codes(&older, &uri, &token);
    assert!(
        !codes.iter().any(|code| code == "E_MIDDLE_UNKNOWN_IMPORT"),
        "helper and Point stay imported: {codes:?}"
    );
    assert!(
        !codes.iter().any(|code| code == "E_MIDDLE_UNRESOLVED_NAME"),
        "helper and Point resolve: {codes:?}"
    );

    fixture.write_lib(&original.replace("const WIDTH: nat = 1", "const WIDTH: nat = 2"));
    let width = host.snapshot().expect("width snapshot");
    read_owner_through_navigation(&width, "app");
    assert_eq!(width.execution_count("owner_tir("), owners);

    fixture.write_lib(&original.replace(
        "struct Unused { data: Bit }",
        "struct Unused { data: Bit, extra: Bit }",
    ));
    let unused_struct = host.snapshot().expect("unused struct snapshot");
    read_owner_through_navigation(&unused_struct, "app");
    assert_eq!(unused_struct.execution_count("owner_tir("), owners);

    fixture.write_lib(&original.replace("use other.unused_name", "use other.renamed"));
    let unused_use = host.snapshot().expect("unused use snapshot");
    read_owner_through_navigation(&unused_use, "app");
    assert_eq!(unused_use.execution_count("owner_tir("), owners);

    fixture.write_lib(&original.replace(
        "struct Point { data: Bit }",
        "struct Point { data: Bit, tag: Bit }",
    ));
    let point = host.snapshot().expect("point snapshot");
    read_owner_through_navigation(&point, "app");
    assert!(point.execution_count("owner_tir(") > owners);
    assert_eq!(
        older
            .input_text(uri_for_module(&older, "lib").as_str())
            .as_deref(),
        Some(original)
    );
    assert!(
        older
            .input_text(uri_for_module(&older, "lib").as_str())
            .unwrap()
            .contains("nat = 1")
    );
}

#[test]
fn length_changing_edit_refreshes_definition_spans() {
    let original = "const WIDTH: nat = 1\nfn helper() -> nat { return 1 }\n";
    let fixture = PairFixture::new(
        original,
        "use lib.helper\ncell Top(y: out Bit) {\n    let n = helper()\n    y := 1\n}\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("older snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let lib_uri = uri_for_module(&older, "lib");
    assert_definition_covers_helper(&older);

    fixture.write_lib(&original.replace("const WIDTH: nat = 1", "const WIDTH: nat = 10"));
    let newer = host.snapshot().expect("shifted snapshot");
    read_owner_through_navigation(&newer, "app");
    assert!(
        newer.execution_count("owner_tir(") > owners,
        "shifted definition spans must rebuild the importing owner"
    );
    assert_definition_covers_helper(&newer);
    assert_definition_covers_helper(&older);
    assert!(
        older
            .input_text(lib_uri.as_str())
            .expect("frozen lib")
            .contains("nat = 1")
    );
    assert!(
        newer
            .input_text(lib_uri.as_str())
            .expect("shifted lib")
            .contains("nat = 10")
    );
}

#[test]
fn field_type_reads_same_named_const() {
    // Same-length value edit. A longer literal would also move Packet's spans.
    let original = "const WIDTH: nat = 8\nstruct Packet { WIDTH: Bit, data: UInt<WIDTH> }\n";
    let edited = original.replace("const WIDTH: nat = 8", "const WIDTH: nat = 9");
    assert_const_width_reaches_type_user(
        original,
        &edited,
        "use lib.Packet\nfn run(p: Packet) -> Packet { return p }\n",
    );
}

#[test]
fn port_type_reads_same_named_const() {
    let original = "const WIDTH: nat = 8\ncell Pipe(WIDTH: in Bit, data: in UInt<WIDTH>) -> y: Bit { y := WIDTH }\n";
    let edited = original.replace("const WIDTH: nat = 8", "const WIDTH: nat = 9");
    assert_const_width_reaches_type_user(
        original,
        &edited,
        "use lib.Pipe\ncell Top(up: in Bit, y: out Bit) {\n    let placed = place Pipe(WIDTH: up, data: 0, y: y)\n}\n",
    );
}

#[test]
fn result_type_reads_same_named_const() {
    let original =
        "const WIDTH: nat = 8\ncell Pipe(data: in Bit) -> WIDTH: UInt<WIDTH> { WIDTH := 0 }\n";
    let edited = original.replace("const WIDTH: nat = 8", "const WIDTH: nat = 9");
    assert_const_width_reaches_type_user(
        original,
        &edited,
        "use lib.Pipe\ncell Top(up: in Bit, y: out UInt<8>) {\n    let placed = place Pipe(data: up, WIDTH: y)\n}\n",
    );
}

fn assert_const_width_reaches_type_user(original: &str, edited: &str, app: &str) {
    let fixture = PairFixture::new(original, app);
    let mut host = fixture.host();
    let older = host.snapshot().expect("older snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let app_uri = uri_for_module(&older, "app");
    let lib_uri = uri_for_module(&older, "lib");
    let token = CancellationToken::new();
    let hir = older
        .hir_analysis_for_uri_with_token(&app_uri, &token)
        .expect("hir query")
        .expect("app hir");
    let width = hir
        .completion_items()
        .into_iter()
        .find(|item| item.label() == "WIDTH" && item.kind() == syl_sema::CompletionKind::Const)
        .expect("UInt<WIDTH> must see const WIDTH");
    let lib_text = older.input_text(lib_uri.as_str()).expect("lib text");
    let decl = lib_text.find("const WIDTH").expect("const WIDTH");
    assert_eq!(width.span().start, decl);
    assert!(
        older
            .source_map()
            .file(width.span().source)
            .expect("const span source")
            .text()
            .contains("nat = 8")
    );
    let codes = stage_codes(&older, &app_uri, &token);
    assert!(
        !codes.iter().any(|code| {
            code == "E_MIDDLE_UNKNOWN_ELAB_IDENTIFIER" || code == "E_MIDDLE_UNRESOLVED_NAME"
        }),
        "WIDTH resolves in the type: {codes:?}"
    );

    fixture.write_lib(edited);
    let newer = host.snapshot().expect("width snapshot");
    read_owner_through_navigation(&newer, "app");
    assert!(
        newer.execution_count("owner_tir(") > owners,
        "editing const WIDTH must recompute the type user"
    );
    assert_eq!(
        older.input_text(lib_uri.as_str()).as_deref(),
        Some(original)
    );
}

#[test]
fn specialized_local_const_tracks_imported_function_body() {
    let lib = r#"fn required(n: nat) -> nat { return n }
cell Guard<N: nat>() {
    const MIN: nat = required(N)
    if MIN > 2 { compile_error("too large") }
}
"#;
    let fixture = PairFixture::new(lib, "use lib.Guard\ncell Top() { inplace Guard<2>() }\n");
    let mut host = fixture.host();
    let before = host.snapshot().unwrap();
    assert!(before.semantic_diagnostics().is_empty());

    fixture.write_lib(&lib.replace("return n", "return n + 1"));
    let after = host.snapshot().unwrap();
    let diagnostics = after.semantic_diagnostics();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("E_MIDDLE_COMPILE_ERROR")
                && d.message.contains("too large")),
        "{diagnostics:?}"
    );
    assert!(before.semantic_diagnostics().is_empty());
}

#[test]
fn parameter_binder_does_not_read_same_named_const() {
    let original = "const x: nat = 1\nfn helper(x: nat) -> nat { return x }\n";
    let fixture = PairFixture::new(
        original,
        "use lib.helper\ncell Top(y: out Bit) {\n    let n = helper(0)\n    y := 1\n}\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("older snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let lib_uri = uri_for_module(&older, "lib");
    assert!(owners >= 1, "hover must execute the importing owner");

    fixture.write_lib(&original.replace("const x: nat = 1", "const x: nat = 2"));
    let newer = host.snapshot().expect("const value snapshot");
    read_owner_through_navigation(&newer, "app");
    assert_eq!(newer.execution_count("owner_tir("), owners);
    assert_eq!(
        older.input_text(lib_uri.as_str()).as_deref(),
        Some(original)
    );

    fixture.write_lib(&original.replace("fn helper(x: nat)", "fn helper(x: Bit)"));
    let signature = host.snapshot().expect("signature snapshot");
    read_owner_through_navigation(&signature, "app");
    assert!(signature.execution_count("owner_tir(") > owners);
    assert!(
        older
            .input_text(lib_uri.as_str())
            .expect("frozen const")
            .contains("nat = 1")
    );
}

fn assert_definition_covers_helper(snapshot: &crate::AnalysisSnapshot) {
    let app_uri = uri_for_module(snapshot, "app");
    let token = CancellationToken::new();
    let hir = snapshot
        .hir_analysis_for_uri_with_token(&app_uri, &token)
        .expect("hir query")
        .expect("app hir");
    let defined = hir
        .definition_at(span_covering(snapshot, &app_uri, "helper"))
        .expect("helper definition");
    assert_eq!(defined.name(), "helper");
    let span = defined.span();
    let text = snapshot
        .source_map()
        .file(span.source)
        .expect("definition span resolves in this snapshot source map")
        .text();
    assert!(
        span.end <= text.len(),
        "span {span:?} exceeds the source map"
    );
    let slice = &text[span.start..span.end];
    assert!(
        slice.contains("helper"),
        "definition span {span:?} slice {slice:?} does not cover helper"
    );
    let declaration = text
        .find("fn helper")
        .expect("fn helper in the definition file");
    assert_eq!(
        span.start, declaration,
        "definition span must start at fn helper in this source map: {text:?}"
    );
}

fn stage_codes(
    snapshot: &crate::AnalysisSnapshot,
    uri: &crate::DocumentUri,
    token: &CancellationToken,
) -> Vec<String> {
    let staged = snapshot
        .package_stage_diagnostics_with_token(uri, token)
        .expect("stages")
        .expect("app stages");
    staged
        .hir()
        .iter()
        .chain(staged.tir())
        .filter_map(|diagnostic| diagnostic.code.clone())
        .collect()
}

#[test]
fn second_named_import_from_the_same_module_resolves() {
    let fixture = PairFixture::new(
        "enum Op { Add, Xor }\ncell skid(up: in Bit) -> down: Bit { down := up }\ncell unused(up: in Bit) -> down: Bit { down := up }\n",
        "use lib.Op\nuse lib.skid\ncell Top(up: in Bit, y: out Bit) {\n    let placed = place skid(up: up, down: y)\n}\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial snapshot");
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");
    let uri = uri_for_module(&older, "app");
    let token = CancellationToken::new();
    let staged = older
        .package_stage_diagnostics_with_token(&uri, &token)
        .expect("stages")
        .expect("app stages");
    let codes = staged
        .hir()
        .iter()
        .chain(staged.tir())
        .filter_map(|diagnostic| diagnostic.code.as_deref())
        .collect::<Vec<_>>();
    assert!(
        !codes.contains(&"E_MIDDLE_UNKNOWN_IMPORT"),
        "named cell import must resolve beside the enum: {codes:?}"
    );
    assert!(
        !codes.contains(&"E_MIDDLE_UNRESOLVED_NAME"),
        "named cell must stay visible: {codes:?}"
    );

    fixture.write_lib(
        "enum Op { Add, Xor }\ncell skid(up: in Bit) -> down: Bit { down := up }\ncell unused(up: in Bit, extra: in Bit) -> down: Bit { down := up }\n",
    );
    let newer = host.snapshot().expect("unused cell signature snapshot");
    read_owner_through_navigation(&newer, "app");
    assert_eq!(newer.execution_count("owner_tir("), owners);
}

#[test]
fn import_cycle_adds_no_duplicate_declaration() {
    let root = TempTree::new();
    fs::write(
        root.path.join("a.syl"),
        "use b.beta\nfn alpha() -> nat { return 1 }\n",
    )
    .unwrap();
    fs::write(
        root.path.join("b.syl"),
        "use a.alpha\nfn beta() -> nat { return 2 }\n",
    )
    .unwrap();
    let mut host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(root.path.clone()));
    host.set_roots(vec![root.path.join("a.syl")]);
    let snapshot = host.snapshot().expect("cycle snapshot");
    let uri = uri_for_module(&snapshot, "a");
    let token = CancellationToken::new();
    let hir = snapshot
        .hir_analysis_for_uri_with_token(&uri, &token)
        .expect("hir query")
        .expect("cycle hir");
    assert!(
        hir.definition_at(span_covering(&snapshot, &uri, "alpha"))
            .is_some()
    );
    let staged = snapshot
        .package_stage_diagnostics_with_token(&uri, &token)
        .expect("stages")
        .expect("cycle stages");
    let codes = staged
        .hir()
        .iter()
        .chain(staged.tir())
        .filter_map(|diagnostic| diagnostic.code.as_deref())
        .collect::<Vec<_>>();
    assert!(
        !codes.contains(&"E_MIDDLE_DUPLICATE_FN"),
        "import cycle must not duplicate the owner: {codes:?}"
    );
    assert!(
        !codes.contains(&"E_MIDDLE_DUPLICATE_CONST"),
        "import cycle must not duplicate a const: {codes:?}"
    );
}

#[test]
fn unused_invalid_import_and_use_only_file_report_unknown_import() {
    let fixture = PairFixture::new(
        "fn helper() -> nat { return 1 }\n",
        "use lib.missing\ncell Top(y: out Bit) { y := 1 }\n",
    );
    let mut host = fixture.host();
    let snapshot = host.snapshot().expect("unused invalid import snapshot");
    let app_uri = uri_for_module(&snapshot, "app");
    let token = CancellationToken::new();
    let codes = stage_codes(&snapshot, &app_uri, &token);
    assert!(
        codes.iter().any(|code| code == "E_MIDDLE_UNKNOWN_IMPORT"),
        "unused broken import must report E_MIDDLE_UNKNOWN_IMPORT: {codes:?}"
    );
    assert!(
        snapshot
            .semantic_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E_MIDDLE_UNKNOWN_IMPORT")),
        "workspace semantic diagnostics must include unused broken import"
    );

    let root = TempTree::new();
    fs::write(root.path.join("b.syl"), "fn helper() -> nat { return 1 }\n").unwrap();
    fs::write(root.path.join("a.syl"), "use b.missing\n").unwrap();
    let mut use_only_host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(root.path.clone()));
    use_only_host.set_roots(vec![root.path.join("a.syl")]);
    let use_only = use_only_host.snapshot().expect("use-only invalid snapshot");
    let a_uri = uri_for_module(&use_only, "a");
    let use_only_codes = stage_codes(&use_only, &a_uri, &token);
    assert!(
        use_only_codes
            .iter()
            .any(|code| code == "E_MIDDLE_UNKNOWN_IMPORT"),
        "use-only file with broken import must report E_MIDDLE_UNKNOWN_IMPORT: {use_only_codes:?}"
    );
    assert!(
        use_only
            .hir_diagnostics_with_token(&token)
            .expect("use-only hir diagnostics")
            .iter()
            .any(|diagnostic| diagnostic.code.as_deref() == Some("E_MIDDLE_UNKNOWN_IMPORT")),
        "workspace HIR diagnostics must include use-only file unknown import"
    );

    fs::write(root.path.join("a.syl"), "use b.helper\n").unwrap();
    let use_only_valid = use_only_host.snapshot().expect("use-only valid snapshot");
    let a_uri = uri_for_module(&use_only_valid, "a");
    assert!(
        stage_codes(&use_only_valid, &a_uri, &token).is_empty(),
        "valid use-only file must have no diagnostics"
    );
    let definition = use_only_valid
        .hir_analysis()
        .definition_at(span_covering(&use_only_valid, &a_uri, "use b.helper"))
        .expect("use-only valid import must stay in HirDesign::imports()");
    assert_eq!(definition.name(), "helper");
}

#[test]
fn valid_unused_import_is_retained_without_breaking_incremental_reuse() {
    let fixture = PairFixture::new(
        "fn helper() -> nat { return 1 }\nfn unused() -> nat { return 0 }\n",
        "use lib.helper\ncell Top(y: out Bit) { y := 1 }\n",
    );
    let mut host = fixture.host();
    let older = host.snapshot().expect("initial unused import snapshot");
    let app_uri = uri_for_module(&older, "app");
    let token = CancellationToken::new();
    let hir = older
        .hir_analysis_for_uri_with_token(&app_uri, &token)
        .expect("app hir")
        .expect("app hir result");
    let definition = hir
        .definition_at(span_covering(&older, &app_uri, "use lib.helper"))
        .expect("valid unused import must stay in HirDesign::imports()");
    assert_eq!(definition.name(), "helper");
    assert!(
        stage_codes(&older, &app_uri, &token).is_empty(),
        "valid unused import must produce no diagnostics"
    );
    read_owner_through_navigation(&older, "app");
    let owners = older.execution_count("owner_tir(");

    fixture.write_lib("fn helper() -> nat { return 2 }\nfn unused() -> nat { return 0 }\n");
    let body_edited = host.snapshot().expect("body edit snapshot");
    read_owner_through_navigation(&body_edited, "app");
    assert_eq!(body_edited.execution_count("owner_tir("), owners);

    fixture.write_lib("fn helper() -> nat { return 2 }\nfn unused(x: nat) -> nat { return 0 }\n");
    let unused_sig_edited = host.snapshot().expect("unused signature edit snapshot");
    read_owner_through_navigation(&unused_sig_edited, "app");
    assert_eq!(unused_sig_edited.execution_count("owner_tir("), owners);
}

#[test]
fn whitespace_in_first_of_one_hundred_cells_only_rechecks_one_owner() {
    let dir = TempTree::new();
    let path = dir.path.join("many.syl");
    let source = (0..100)
        .map(|i| {
            if i == 99 {
                "cell C99(x99: in UInt<8>, y99: out UInt<8>) {
            @sv_attr(\"keep\") mem words:[pow2(1)] UInt<128> = [0x1_0000_0000_0000_0000,0]
            y99 := (x99 >>> 1)[0 +: 8] }\n"
                    .to_owned()
            } else {
                format!("cell C{i}(x{i}: in Bit, y{i}: out Bit) {{ y{i} := x{i} }}\n")
            }
        })
        .collect::<String>();
    fs::write(&path, &source).unwrap();
    let mut host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(dir.path.clone()));
    host.set_roots(vec![path.clone()]);
    let older = host.snapshot().unwrap();
    read_owner_through_navigation(&older, "many");
    let uri = uri_for_module(&older, "many");
    let hir = older.execution_count("owner_hir(");
    let tir = older.execution_count("owner_tir(");
    assert_eq!(tir, 100);
    fs::write(&path, source.replacen(":=", ":= ", 1)).unwrap();
    let newer = host.snapshot().unwrap();
    read_owner_through_navigation(&newer, "many");
    assert_eq!(newer.execution_count("owner_hir(") - hir, 1);
    assert_eq!(newer.execution_count("owner_tir(") - tir, 1);
    for snapshot in [&newer, &older] {
        let token = CancellationToken::new();
        let hir = snapshot
            .hir_analysis_for_uri_with_token(&uri, &token)
            .unwrap()
            .unwrap();
        let expected = span_covering(snapshot, &uri, "C99");
        assert_eq!(
            hir.design().defs().last().unwrap().span.start,
            expected.start - 5
        );
        let tir = snapshot
            .tir_analysis_for_uri_with_token(&uri, &token)
            .unwrap()
            .unwrap();
        let mut x = span_covering(snapshot, &uri, "x99 >>>");
        x.end -= 4;
        assert_eq!(tir.hover_at(x).unwrap().span(), x);
        let literal = span_covering(snapshot, &uri, "0x1_0000_0000_0000_0000");
        assert!(hir.design().exprs().iter().any(|e| e.span == literal));
        assert!(snapshot.semantic_diagnostics().is_empty());
        assert_eq!(snapshot.hwir().unwrap().modules().len(), 100);
    }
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
