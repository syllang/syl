//! Direct aliases share owner queries without sharing declaration identities.

use std::{fmt::Write, fs};

use syl_sema::{HirFactId, ir::const_mir::ConstValue};

use super::{TempTree, span_covering, uri_for_module};
use crate::{AnalysisHost, AnalysisSnapshot, ProjectConfig};

fn host(tree: &TempTree) -> AnalysisHost {
    let mut host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(tree.path.clone()));
    host.set_roots(vec![tree.path.join("app.syl")]);
    host
}

fn widths(snapshot: &AnalysisSnapshot) -> Vec<String> {
    let Some(design) = snapshot.hwir() else {
        return Vec::new();
    };
    let top = design
        .modules()
        .iter()
        .find(|module| module.name() == "Top")
        .unwrap();
    top.ports()
        .iter()
        .map(|port| port.width().to_string())
        .collect()
}

fn compare_cold(tree: &TempTree, warm: &AnalysisSnapshot) {
    let cold = host(tree).snapshot().unwrap();
    assert_eq!(warm.diagnostics(), cold.diagnostics());
    assert_eq!(warm.semantic_diagnostics(), cold.semantic_diagnostics());
    assert_eq!(widths(warm), widths(&cold));
}

#[test]
fn a_chain_shares_queries_and_retains_each_definition_and_hover() {
    let tree = TempTree::new();
    let mut text = String::new();
    for i in 0..64 {
        writeln!(text, "const A{i} = (A{})", i + 1).unwrap();
    }
    text.push_str("const A64 = 8\ncell Top(x: in UInt<A0>) {}\n");
    fs::write(tree.path.join("app.syl"), text).unwrap();
    let snapshot = host(&tree).snapshot().unwrap();
    let hir = snapshot.hir_analysis();
    let tir = snapshot.tir_analysis().unwrap();
    let uri = uri_for_module(&snapshot, "app");
    assert_eq!(hir.def_count(), 66);
    for i in 1..=64 {
        let mut span = span_covering(&snapshot, &uri, &format!("(A{i})"));
        span.start += 1;
        span.end -= 1;
        let definition = hir.definition_at(span).unwrap();
        assert_eq!(definition.name(), format!("A{i}"));
        assert_eq!(hir.hover_at(span).unwrap().text(), format!("const A{i}"));
    }
    for id in tir.design().hir().consts().keys() {
        assert_eq!(
            tir.facts().consts().value(HirFactId::Def(*id)),
            Some(ConstValue::Nat(8))
        );
    }
    // The chain head, terminal expression and cell each supply an arena.
    assert_eq!(snapshot.execution_count("owner_hir("), 3);
    assert_eq!(snapshot.execution_count("owner_tir("), 3);
    assert_eq!(widths(&snapshot), ["8"]);
}

#[test]
fn alias_edits_update_types_cycles_and_source_locations() {
    let tree = TempTree::new();
    let mut host = host(&tree);
    for (index, (leaf, expected, error)) in [
        ("8", Some("8"), None),
        ("9", Some("9"), None),
        ("true", None, Some("E_MIDDLE_TYPE_MISMATCH")),
        ("A", None, Some("E_MIDDLE_CONST_CYCLE")),
        ("12", Some("12"), None),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(tree.path.join("app.syl"), format!(
            "{}const B = (C)\nconst Leaf = {leaf}\nconst A = B\nconst C = Leaf\nfn size(n: nat) -> nat {{ n }}\nconst W = size(A)\ncell Top(x: in UInt<W>) {{}}\n",
            "\n".repeat(index),
        )).unwrap();
        let snapshot = host.snapshot().unwrap();
        compare_cold(&tree, &snapshot);
        let diagnostics = snapshot.semantic_diagnostics();
        if let Some(code) = error {
            assert!(
                diagnostics.iter().any(|d| d.code.as_deref() == Some(code)),
                "{diagnostics:?}"
            );
        } else {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
        assert_eq!(widths(&snapshot), expected.into_iter().collect::<Vec<_>>());
        let uri = uri_for_module(&snapshot, "app");
        let mut span = span_covering(&snapshot, &uri, "(C)");
        span.start += 1;
        span.end -= 1;
        let def = snapshot.hir_analysis().definition_at(span).unwrap();
        assert_eq!(
            def.span().start,
            span_covering(&snapshot, &uri, "const C").start
        );
    }
}

#[test]
fn same_named_aliases_respect_local_shadowing_and_import_edits() {
    let tree = TempTree::new();
    fs::write(tree.path.join("app.syl"),
        "use left.Left\nuse right.Right\nconst Width = 9\nconst Local = Width\nfn shadow(Width: nat) -> nat { Width }\nconst S = shadow(3)\ncell Top(l: in UInt<Left>, r: in UInt<Right>, g: in UInt<Local>, s: in UInt<S>) {}\n"
    ).unwrap();
    fs::write(
        tree.path.join("right.syl"),
        "use b.Width\nconst Right = Width\n",
    )
    .unwrap();
    fs::write(
        tree.path.join("a.syl"),
        "const Width = K\nconst K = V\nconst V = 4\n",
    )
    .unwrap();
    let mut host = host(&tree);
    for (module, value, left) in [
        ("a", "5", "4"),
        ("a", "7", "4"),
        ("b", "7", "7"),
        ("a", "6", "4"),
    ] {
        fs::write(
            tree.path.join("b.syl"),
            format!("const Width = K\nconst K = V\nconst V = {value}\n"),
        )
        .unwrap();
        fs::write(
            tree.path.join("left.syl"),
            format!("use {module}.Width\nconst Left = Width\n"),
        )
        .unwrap();
        let snapshot = host.snapshot().unwrap();
        compare_cold(&tree, &snapshot);
        let diagnostics = snapshot.semantic_diagnostics();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(widths(&snapshot), [left, value, "9", "3"]);
    }
}

#[test]
fn locked_dependency_alias_changes_reach_the_calling_module() {
    use crate::ProjectManifest;

    let tree = TempTree::new();
    let root = tree.path.join("syl.toml");
    let app = tree.path.join("app.syl");
    let library = tree.path.join("vendor");
    fs::create_dir(&library).unwrap();
    fs::write(
        &root,
        "schema_version=1\n[dependencies]\next={path='vendor', package='widths', version='1.0.0'}\n",
    )
    .unwrap();
    fs::write(
        library.join("syl.toml"),
        "schema_version=1\n[project]\nname='widths'\nversion='1.0.0'\n",
    )
    .unwrap();
    fs::write(&app, "use ext.size.Width\ncell Top(x: in UInt<Width>) {}\n").unwrap();
    let source = library.join("size.syl");
    fs::write(&source, "const Width = A\nconst A = B\nconst B = 4\n").unwrap();
    let manifest = ProjectManifest::update_lockfile(&root).unwrap();
    let mut host = AnalysisHost::from_manifest(&manifest).unwrap();
    host.set_roots(vec![app.clone()]);
    let original = host.snapshot().unwrap();
    assert_eq!(widths(&original), ["4"]);

    fs::write(&source, "const Width = A\nconst A = B\nconst B = 7\n").unwrap();
    let next = ProjectManifest::update_lockfile(&root).unwrap();
    host.apply_manifest(&next).unwrap();
    let newer = host.snapshot().unwrap();
    let cold = AnalysisHost::from_manifest(&next)
        .unwrap()
        .load(&[app])
        .unwrap();
    assert_eq!(newer.semantic_diagnostics(), cold.semantic_diagnostics());
    assert_eq!(widths(&newer), widths(&cold));
    assert_eq!(widths(&newer), ["7"]);
    assert_eq!(widths(&original), ["4"]);
}
