use crate::{
    AnalysisHost, AnalysisSnapshot, CancellationToken, DocumentUri, DocumentVersion, ProjectConfig,
    ProjectError,
};
use syl_sema::{OpaqueItemKind, OpaqueItemSummary, SummaryLatencyClass};

fn digest(snapshot: &AnalysisSnapshot) -> String {
    let value = snapshot.content_digest(&CancellationToken::new()).unwrap();
    assert_eq!(value.len(), 64);
    assert!(
        value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    value
}

#[test]
fn disk_and_versioned_overlay_match_only_for_identical_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("design.syl");
    let source = "// 💡\r\ncell Top(d: in Bit) -> q: Bit { q := d }\r\n";
    std::fs::write(&path, source).unwrap();
    let new_host = || AnalysisHost::with_config(ProjectConfig::new().with_no_std(true));
    let disk = new_host().load(std::slice::from_ref(&path)).unwrap();
    let uri = disk.files()[0].uri().clone();
    let mut host = new_host();
    host.open_document(uri.clone(), source.into(), DocumentVersion::new(42));
    let overlay = host.load(&[path]).unwrap();
    let original = digest(&disk);
    assert_eq!(digest(&overlay), original);
    host.update_document(&uri, source.replace("\r\n", "\n"))
        .unwrap();
    assert_ne!(digest(&host.snapshot().unwrap()), original);
    assert_eq!(digest(&overlay.clone()), original);
    host.update_document(&uri, source.into()).unwrap();
    assert_eq!(digest(&host.snapshot().unwrap()), original);
}

#[test]
fn digest_is_order_independent_and_covers_logical_uris() {
    let input = |names: [&str; 2]| {
        let mut host = AnalysisHost::new();
        for name in names {
            host.open_document(
                DocumentUri::new(name),
                "// same\n".into(),
                DocumentVersion::new(1),
            );
        }
        digest(&host.snapshot().unwrap())
    };
    let a = "untitled:one";
    let b = "untitled:two";
    assert_eq!(input([a, b]), input([b, a]));
    assert_ne!(input([a, b]), input([a, "untitled:three"]));
}

#[test]
fn contract_changes_and_cancellation_do_not_reuse_a_previous_digest() {
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new("untitled:top"),
        "cell Top() {}".into(),
        DocumentVersion::new(1),
    );
    let baseline = host.snapshot().unwrap();
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        baseline.content_digest(&cancelled),
        Err(ProjectError::Cancelled)
    ));
    let original = digest(&baseline);
    assert!(matches!(
        baseline.content_digest(&cancelled),
        Err(ProjectError::Cancelled)
    ));
    let mut publish = |latency| {
        host.clear_opaque_summaries();
        host.register_opaque_summary(
            OpaqueItemSummary::builder(OpaqueItemKind::PrecompiledCell, "Vendor")
                .latency_class(latency)
                .build(),
        );
        digest(&host.snapshot().unwrap())
    };
    let sequential = publish(SummaryLatencyClass::Sequential);
    assert_ne!(sequential, original);
    assert_ne!(sequential, publish(SummaryLatencyClass::Transparent));
    assert_eq!(digest(&baseline), original);
}
