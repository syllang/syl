//! Fresh hosts can reuse Salsa results until either publishes an edit.
use crate::{AnalysisHost, AnalysisSnapshot, CancellationToken, DocumentUri, DocumentVersion};

const BASE: &str = "cell Top(y: out Bit) { y := 1 }";
const BAD: &str = "cell Top(y: out Bit) { y := missing }";
const URI: &str = "untitled:syl/publication";

fn load(source: &str, version: u64) -> (AnalysisHost, AnalysisSnapshot) {
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new(URI),
        source.into(),
        DocumentVersion::new(version),
    );
    let snapshot = host.snapshot().unwrap();
    (host, snapshot)
}

#[test]
fn identical_hosts_detach_on_concurrent_publication_and_retain_old_answers() {
    let (mut left, earlier) = load(BASE, 1);
    let (mut right, peer) = load(BASE, 1);
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(earlier.hwir_with_token(&cancelled).is_err());
    assert!(std::ptr::eq(earlier.hwir().unwrap(), peer.hwir().unwrap()));
    let changed = std::thread::spawn(move || {
        left.update_document(&DocumentUri::new(URI), BAD.into())
            .unwrap();
        let bad = left.snapshot().unwrap();
        assert!(!bad.semantic_diagnostics().is_empty());
        assert!(bad.hwir().is_none());
        bad
    });
    right
        .update_document(&DocumentUri::new(URI), BASE.replace("Top", "Other"))
        .unwrap();
    let latest = right.snapshot().unwrap();
    assert_eq!(latest.hwir().unwrap().modules()[0].name(), "Other");
    let bad = changed.join().unwrap();
    assert!(bad.hwir().is_none());
    for snapshot in [peer, earlier] {
        assert!(snapshot.semantic_diagnostics().is_empty());
        assert_eq!(snapshot.hwir().unwrap().modules()[0].name(), "Top");
        assert_eq!(snapshot.input_text(URI).as_deref(), Some(BASE));
    }
}

#[test]
fn differing_versions_and_differing_sources_do_not_share() {
    let (_first, first) = load(BASE, 1);
    let (_second, second) = load(BASE, 2);
    assert!(!std::ptr::eq(first.hwir().unwrap(), second.hwir().unwrap()));
    let (_third, third) = load(BAD, 2);
    assert!(third.hwir().is_none());
    assert!(second.semantic_diagnostics().is_empty());
}

#[test]
fn weak_slot_does_not_keep_a_project_alive_after_hosts_close() {
    let (only, snapshot) = load(BASE, 1);
    assert!(snapshot.hwir().is_some());
    drop(only);
    let (_host, fresh) = load(BASE, 1);
    assert_eq!(fresh.execution_count("workspace_elaboration("), 0);
    assert!(!std::ptr::eq(
        snapshot.hwir().unwrap(),
        fresh.hwir().unwrap()
    ));
}

#[test]
fn unchanged_hosts_reuse_parsing_and_hardware_after_other_publications() {
    let (mut left, first) = load(BASE, 1);
    let (mut right, second) = load(BASE, 1);
    let _unrelated = load(BAD, 1);
    for (host, prior) in [(&mut left, &first), (&mut right, &second)] {
        let again = host.snapshot().unwrap();
        assert!(std::ptr::eq(prior.files()[0].ast(), again.files()[0].ast()));
        assert!(std::ptr::eq(prior.hwir().unwrap(), again.hwir().unwrap()));
    }
    left.update_document(&DocumentUri::new(URI), BAD.into())
        .unwrap();
    assert!(left.snapshot().unwrap().hwir().is_none());
    let unchanged = right.snapshot().unwrap();
    assert!(std::ptr::eq(
        second.files()[0].ast(),
        unchanged.files()[0].ast()
    ));
    assert!(unchanged.hwir().is_some());
    assert!(second.hwir().is_some());
}

#[test]
fn fresh_load_does_not_adopt_memos_from_an_incrementally_edited_host() {
    let (mut host, initial) = load(BAD, 1);
    assert!(initial.hwir().is_none());
    host.update_document(&DocumentUri::new(URI), BASE.into())
        .unwrap();
    let edited = host.snapshot().unwrap();
    let checked = edited.hwir().unwrap();
    let (_fresh, cold) = load(BASE, 2);
    assert_eq!(cold.execution_count("workspace_elaboration("), 0);
    assert!(!std::ptr::eq(checked, cold.hwir().unwrap()));
}
