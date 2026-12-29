use super::*;

#[test]
fn a_focus_follows_the_declaring_instance_including_inline_frames() {
    let snapshot = snapshot(CHAIN);
    let index = index(&snapshot, "Top");
    let token = CancellationToken::new();
    for (name, parent) in [("a.q", "Top.a"), ("Top.b.q", "Top.b")] {
        let options = InspectOptions {
            signal: Some(name.into()),
            ..InspectOptions::default()
        };
        let full = index.inspect(&options, &token).unwrap();
        let focus = index.inspect_focused(&options, &token).unwrap();
        assert_eq!(focus.schema_version, 2);
        assert_eq!(focus.top, full.top);
        assert_eq!(Some(focus.selected), full.selected);
        assert_eq!(focus.signals.as_slice(), full.signals);
        assert_eq!(focus.paths, full.paths);
        assert_eq!(focus.truncated, full.truncated);
        assert_eq!(focus.hierarchy_total, full.hierarchy.len());
        assert_eq!(focus.hierarchy.len(), 2);
        assert_eq!(focus.hierarchy[0], full.hierarchy[0]);
        assert_eq!(focus.hierarchy[1].id, parent);
        assert_eq!(focus.hierarchy[1].parent.as_deref(), Some("Top"));
        assert_eq!(focus.cdc_edges_total, 0);
        assert!(focus.cdc_edges.is_empty());
    }
    assert_eq!(
        index.inspect_focused(&InspectOptions::default(), &token),
        Err(HardwareError::MissingSignal)
    );
    token.cancel();
    assert_eq!(
        index.inspect_focused(&InspectOptions::default(), &token),
        Err(HardwareError::Cancelled)
    );
}

#[test]
fn focused_crossings_include_data_and_clock_endpoints_and_report_global_totals() {
    let snapshot = snapshot(include_str!("../../../../examples/std/cdc.syl"));
    let index = index(&snapshot, "PulseSynchronizer");
    let all = inspect(&index, None);
    for (name, count) in [
        ("previous", 0),
        ("synced.stage1", 1),
        ("synced.sync_out", 1),
        ("synced.async_in", 2),
        ("src_clk", 2),
        ("dst_clk", 2),
    ] {
        let focus = index
            .inspect_focused(
                &InspectOptions {
                    signal: Some(name.into()),
                    ..InspectOptions::default()
                },
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(focus.cdc_edges_total, 2);
        assert_eq!(focus.cdc_edges.len(), count, "{name}");
        assert!(
            focus
                .cdc_edges
                .iter()
                .all(|edge| all.cdc_edges.contains(edge))
        );
    }
}
