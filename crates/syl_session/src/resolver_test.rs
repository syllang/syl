use super::ModulePath;
use crate::{DocumentUri, ProjectResolver, SourceDocument};
use syl_span::SourceId;

#[test]
fn module_path_value_object_validates_fallback_identity() {
    let resolver = ProjectResolver::new();
    let document = SourceDocument::from_overlay(
        DocumentUri::new("untitled:syl/controller"),
        "cell Controller(out Bit) {}".to_string(),
        crate::DocumentVersion::new(1),
        None,
    );

    let (path, diagnostics) = ModulePath::for_document(&resolver, &document, SourceId::new(0));

    assert_eq!(path.parts, vec!["controller"]);
    assert!(diagnostics.is_empty());
}

#[test]
fn module_path_value_object_reports_invalid_fallback_segment() {
    let resolver = ProjectResolver::new();
    let document = SourceDocument::from_overlay(
        DocumentUri::new("untitled:syl/controller-v2"),
        "cell Controller(out Bit) {}".to_string(),
        crate::DocumentVersion::new(1),
        None,
    );

    let (path, diagnostics) = ModulePath::for_document(&resolver, &document, SourceId::new(0));

    assert_eq!(path.parts, vec!["controller-v2"]);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        diagnostics[0].code.as_deref(),
        Some("E_INVALID_MODULE_PATH")
    );
}

#[test]
fn dotted_filename_does_not_shadow_a_segmented_module_path() {
    use crate::{AnalysisHost, ProjectConfig};
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("a.b.syl"), "cell A() {}").unwrap();
    fs::write(root.join("a/b.syl"), "cell B() {}").unwrap();
    fs::write(root.join("app.syl"), "use a.b.B\ncell Top() { place B() }").unwrap();
    let mut host =
        AnalysisHost::with_config(ProjectConfig::new().with_workspace_root(root.to_owned()));
    let snapshot = host.load(&[root.to_owned()]).unwrap();
    let diagnostics = snapshot.diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(
        diagnostics[0].code.as_deref(),
        Some("E_INVALID_MODULE_PATH")
    );
    let semantic = snapshot.semantic_diagnostics();
    assert!(semantic.is_empty(), "{semantic:?}");
    let design = snapshot.hir_analysis().design();
    let mut names = design
        .defs()
        .iter()
        .filter_map(|d| design.def_name(d.id))
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["B", "Top"]);
}

#[test]
fn numbered_editor_buffers_keep_their_uris_and_distinct_valid_identities() {
    let mut host = crate::AnalysisHost::new();
    let first = DocumentUri::new("untitled:Untitled-1");
    let second = DocumentUri::new("untitled:Untitled-2");
    for (uri, cell) in [(&first, "First"), (&second, "Second")] {
        host.open_document(
            uri.clone(),
            format!("cell {cell}(x: in Bit) -> y: Bit {{ y := x }}"),
            crate::DocumentVersion::new(1),
        );
    }
    let snapshot = host.snapshot().unwrap();
    assert!(
        snapshot.diagnostics().is_empty(),
        "{:?}",
        snapshot.diagnostics()
    );
    let first = snapshot.file_by_uri(&first).unwrap();
    let second = snapshot.file_by_uri(&second).unwrap();
    assert_ne!(first.module_path(), second.module_path());
    assert!(snapshot.hwir().is_some());
}

#[test]
fn scratch_identity_is_limited_to_the_numbered_editor_uri_form() {
    for uri in [
        "untitled:Untitled-",
        "untitled:Untitled-1a",
        "untitled:syl/Untitled-2",
    ] {
        let document = SourceDocument::from_overlay(
            DocumentUri::new(uri),
            String::new(),
            crate::DocumentVersion::new(1),
            None,
        );
        let (_, diagnostics) =
            ModulePath::for_document(&ProjectResolver::new(), &document, SourceId::new(0));
        assert_eq!(
            diagnostics[0].code.as_deref(),
            Some("E_INVALID_MODULE_PATH"),
            "{uri}"
        );
    }
}
