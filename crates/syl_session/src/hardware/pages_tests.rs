use super::*;
use crate::hardware::{DocumentPage, DocumentTarget, MAX_PAGE_SIZE, PageRequest};

fn options(signal: &str) -> InspectOptions {
    InspectOptions {
        signal: Some(signal.into()),
        max_paths: 1,
        ..InspectOptions::default()
    }
}

#[test]
fn every_page_is_a_contiguous_slice_even_across_the_driver_consumer_boundary() {
    let snapshot = snapshot(CHAIN);
    let index = index(&snapshot, "Top");
    let token = CancellationToken::new();
    let options = options("a.q");
    let expected = index.inspect_focused(&options, &token).unwrap();
    assert!(expected.page.is_none());
    let signal = &expected.signals[0];
    assert!(!signal.drivers.is_empty() && !signal.consumers.is_empty());
    let total = signal.drivers.len() + signal.consumers.len();
    for size in [1, 2, signal.drivers.len(), total - 1, total, MAX_PAGE_SIZE] {
        let mut drivers = Vec::new();
        let mut consumers = Vec::new();
        let mut cursor = None;
        let mut key = None;
        loop {
            let mut part = index
                .inspect_focused_page(
                    &options,
                    PageRequest {
                        size,
                        cursor: cursor.as_deref(),
                    },
                    &token,
                )
                .unwrap();
            let page = part.page.take().unwrap();
            assert_eq!(page.drivers, signal.drivers.len());
            assert_eq!(page.consumers, signal.consumers.len());
            assert_eq!(page.info.total, total);
            assert_eq!(page.info.offset, drivers.len() + consumers.len());
            let saved = key.get_or_insert_with(|| page.info.snapshot.clone());
            assert_eq!(*saved, page.info.snapshot);
            let entry = &mut part.signals[0];
            assert_eq!(
                entry.drivers.len() + entry.consumers.len(),
                size.min(total - page.info.offset)
            );
            drivers.append(&mut entry.drivers);
            consumers.append(&mut entry.consumers);
            entry.drivers.clone_from(&signal.drivers);
            entry.consumers.clone_from(&signal.consumers);
            assert_eq!(part, expected);
            cursor = page.info.next;
            if cursor.is_none() {
                break;
            }
            assert!(drivers.len() + consumers.len() < total);
        }
        assert_eq!(drivers, signal.drivers);
        assert_eq!(consumers, signal.consumers);
    }
}

#[test]
fn empty_pages_and_single_cursor_hits_keep_distinct_meanings() {
    let text = "cell Top(unused: in Bit, x: in Bit) -> y: Bit { y := x }";
    let snapshot = snapshot(text);
    let index = index(&snapshot, "Top");
    let uri = DocumentUri::new("untitled:syl/design");
    let page = PageRequest {
        size: 2,
        cursor: None,
    };
    let token = CancellationToken::new();
    let at = |col| {
        index
            .inspect_document_page(
                DocumentTarget {
                    uri: &uri,
                    position: Some(SourcePosition::new(0, col)),
                },
                &InspectOptions::default(),
                page,
                &token,
            )
            .unwrap()
    };
    let DocumentPage::Candidates {
        candidates,
        page: info,
    } = at(0)
    else {
        panic!("expected a cursor miss")
    };
    assert!(candidates.is_empty());
    assert_eq!(info.total, 0);
    assert_eq!(info.next, None);
    let DocumentPage::Inspection(hit) = at(text.find("unused").unwrap()) else {
        panic!("expected a unique signal")
    };
    assert_eq!(hit.selected, "Top.unused");
    let empty = hit.page.unwrap();
    assert_eq!(
        (empty.info.total, empty.drivers, empty.consumers),
        (0, 0, 0)
    );
    assert_eq!(empty.info.next, None);
    assert_eq!(empty.info.snapshot, info.snapshot);
}

#[test]
fn cursor_is_bound_to_snapshot_scope_limits_and_selection() {
    let first = snapshot(CHAIN);
    let source = index(&first, "Top");
    let token = CancellationToken::new();
    let opts = options("a.q");
    let page = PageRequest {
        size: 1,
        cursor: None,
    };
    let initial = source.inspect_focused_page(&opts, page, &token).unwrap();
    let next = initial.page.unwrap().info.next.unwrap();
    let continued = PageRequest {
        size: 1,
        cursor: Some(&next),
    };
    assert!(
        source
            .inspect_focused_page(&opts, continued, &token)
            .is_ok()
    );
    let fail = |i: &HardwareIndex, opts: &InspectOptions, page: PageRequest<'_>| {
        assert_eq!(
            i.inspect_focused_page(opts, page, &token),
            Err(HardwareError::StaleCursor)
        );
    };
    fail(&source, &options("b.q"), continued);
    fail(
        &source,
        &opts,
        PageRequest {
            size: 2,
            ..continued
        },
    );
    fail(
        &source,
        &InspectOptions {
            max_depth: 5,
            ..opts.clone()
        },
        continued,
    );
    fail(
        &source,
        &InspectOptions {
            max_paths: 5,
            ..opts.clone()
        },
        continued,
    );
    let changed = snapshot(&format!("{CHAIN}\n// new source"));
    fail(&index(&changed, "Top"), &opts, continued);
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new("untitled:syl/design"),
        CHAIN.into(),
        DocumentVersion::new(2),
    );
    let fresh = host.snapshot().unwrap();
    assert_eq!(
        first.content_digest(&token).unwrap(),
        fresh.content_digest(&token).unwrap()
    );
    fail(&index(&fresh, "Top"), &opts, continued);
    let forged = next.replacen("1.", "2.", 1);
    fail(
        &source,
        &opts,
        PageRequest {
            size: 1,
            cursor: Some(&forged),
        },
    );
    for bad in ["", "1.abc", "0", "-1.🚧", &"a".repeat(4096)] {
        let request = PageRequest {
            size: 1,
            cursor: Some(bad),
        };
        assert_eq!(
            source.inspect_focused_page(&opts, request, &token),
            Err(HardwareError::InvalidCursor)
        );
    }
    for size in [0, MAX_PAGE_SIZE + 1, usize::MAX] {
        let request = PageRequest { size, cursor: None };
        assert!(matches!(
            source.inspect_focused_page(&opts, request, &token),
            Err(HardwareError::InvalidLimit { .. })
        ));
    }
    token.cancel();
    assert_eq!(
        source.inspect_focused_page(&opts, continued, &token),
        Err(HardwareError::Cancelled)
    );
}

#[test]
fn candidate_pages_are_sorted_and_do_not_accept_edge_cursors() {
    let snapshot = snapshot(CHAIN);
    let index = index(&snapshot, "Top");
    let uri = DocumentUri::new("untitled:syl/design");
    let line = CHAIN.lines().nth(2).unwrap();
    let pos = SourcePosition::new(2, line.find('q').unwrap());
    let token = CancellationToken::new();
    let query = |position, options: &InspectOptions, cursor: Option<&str>| {
        index.inspect_document_page(
            DocumentTarget {
                uri: &uri,
                position,
            },
            options,
            PageRequest { size: 1, cursor },
            &token,
        )
    };
    let empty = InspectOptions::default();
    let DocumentPage::Candidates {
        candidates: first,
        page,
    } = query(Some(pos), &empty, None).unwrap()
    else {
        panic!("multiple instances expected")
    };
    assert_eq!(first, ["Top.a.q"]);
    assert_eq!(page.total, 2);
    let next = page.next.as_deref().unwrap();
    let DocumentPage::Candidates {
        candidates: last,
        page,
    } = query(Some(pos), &empty, Some(next)).unwrap()
    else {
        panic!("multiple instances expected")
    };
    assert_eq!(last, ["Top.b.q"]);
    assert_eq!(page.next, None);
    let specific = InspectOptions {
        signal: Some(first[0].clone()),
        ..empty.clone()
    };
    assert!(matches!(
        query(None, &specific, Some(next)),
        Err(HardwareError::StaleCursor)
    ));
    let DocumentPage::Inspection(detail) = query(None, &specific, None).unwrap() else {
        panic!("exact ID expected")
    };
    let edge_page = detail.page.unwrap().info;
    assert_eq!(edge_page.snapshot, page.snapshot);
    assert!(matches!(
        query(Some(pos), &empty, edge_page.next.as_deref()),
        Err(HardwareError::StaleCursor)
    ));
    assert!(matches!(
        query(Some(SourcePosition::new(0, 0)), &empty, Some(next)),
        Err(HardwareError::StaleCursor)
    ));
}
