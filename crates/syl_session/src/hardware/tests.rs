use super::{
    Bindings, CrossingEvidence, CrossingKind, Direction, EdgeKind, HardwareError, HardwareIndex,
    InspectOptions, Inspection, InstanceKind, LatencyReason, ParamValue, PathStop, ResetMode,
    ResetPolarity, Role, Signal, SignalKind,
};
use syl_span::SourcePosition;

use crate::{AnalysisHost, AnalysisSnapshot, CancellationToken, DocumentUri, DocumentVersion};

fn snapshot(source: &str) -> AnalysisSnapshot {
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new("untitled:syl/design"),
        source.to_owned(),
        DocumentVersion::new(1),
    );
    host.snapshot().unwrap()
}

fn index(snapshot: &AnalysisSnapshot, top: &str) -> HardwareIndex {
    assert!(
        snapshot.diagnostics().is_empty(),
        "{:?}",
        snapshot.diagnostics()
    );
    assert!(
        snapshot.semantic_diagnostics().is_empty(),
        "{:?}",
        snapshot.semantic_diagnostics()
    );
    HardwareIndex::build(snapshot, Some(top), &CancellationToken::new()).unwrap()
}

fn inspect(index: &HardwareIndex, signal: Option<&str>) -> Inspection {
    index
        .inspect(
            &InspectOptions {
                signal: signal.map(str::to_owned),
                ..InspectOptions::default()
            },
            &CancellationToken::new(),
        )
        .unwrap()
}

#[test]
fn a_register_terminates_combinational_paths() {
    let snapshot = snapshot(
        "cell Top(clk: in Clock, x: in Bit) -> y: Bit {
        reg q: Bit
        next q := x
        y := q
    }",
    );
    let index = index(&snapshot, "Top");
    let query = inspect(&index, Some("y"));
    assert_eq!(query.signals[0].latency.cycles, Some(1));
    assert_eq!(query.signals[0].clocks, ["Top.clk"]);
    assert_eq!(query.paths[0].signals, ["Top.y", "Top.q"]);
}

fn signal<'a>(inspection: &'a Inspection, name: &str) -> &'a Signal {
    inspection
        .signals
        .iter()
        .find(|s| s.id == name)
        .unwrap_or_else(|| {
            panic!(
                "missing {name}, got {:?}",
                inspection.signals.iter().map(|s| &s.id).collect::<Vec<_>>()
            )
        })
}

const CHAIN: &str = r#"
cell Stage(clk: in Clock, rst: in Reset<Async, ActiveLow>, i: in Bit) -> y: Bit {
    reg q: Bit reset(rst, 0)
    next q := i
    y := q
}
cell Top(clk: in Clock, rst: in Reset<Async, ActiveLow>, i: in Bit) -> y: Bit {
    let a = inplace Stage(clk: clk, rst: rst, i: i)
    let b = place Stage(clk: clk, rst: rst, i: a)
    y := b
}
"#;

#[test]
fn inline_and_placed_stages_preserve_use_sites_clocks_resets_and_latency() {
    let snapshot = snapshot(CHAIN);
    let index = index(&snapshot, "Top");
    let all = inspect(&index, None);
    assert_eq!(all.schema_version, 1);
    assert!(all.paths.is_empty());
    assert_eq!(all.hierarchy.len(), 3);
    let inline = &all.hierarchy[1];
    assert_eq!(inline.id, "Top.a");
    assert_eq!(inline.kind, InstanceKind::Inline);
    let placed = &all.hierarchy[2];
    assert_eq!(placed.id, "Top.b");
    assert_eq!(placed.parent.as_deref(), Some("Top"));
    assert_eq!(placed.canonical_path.as_deref(), Some("design.Stage"));
    let source = placed.source.as_ref().unwrap();
    assert!(CHAIN[source.byte_start..source.byte_end].contains("place Stage"));
    for id in ["Top.a.q", "Top.b.q"] {
        let q = signal(&all, id);
        assert_eq!(q.kind, SignalKind::Register);
        assert_eq!(q.clocks, ["Top.clk"]);
        let reset = q.reset.as_ref().unwrap();
        assert_eq!(reset.signal, "Top.rst");
        assert_eq!(reset.mode, ResetMode::Async);
        assert_eq!(reset.polarity, ResetPolarity::ActiveLow);
        let data = q.drivers.iter().find(|d| d.role == Role::Data).unwrap();
        let site = data.source.as_ref().unwrap();
        assert_eq!(&CHAIN[site.byte_start..site.byte_end], "next q := i");
        assert_eq!(data.kind, EdgeKind::Register);
    }
    assert_eq!(signal(&all, "Top.y").latency.cycles, Some(2));
    assert_eq!(signal(&all, "Top.a").drivers[0].expansions, ["Top.a"]);
    assert!(
        signal(&all, "Top.a")
            .consumers
            .iter()
            .any(|c| c.signal.as_deref() == Some("Top.b.i"))
    );
    let paths = inspect(&index, Some("Top.a")).paths;
    assert_eq!(paths[0].signals, ["Top.a", "Top.a.q"]);
    assert_eq!(paths[1].signals, ["Top.a", "Top.b.i", "Top.b.q"]);
    assert!(paths.iter().all(|path| path.stop == PathStop::Sequential));
    assert_eq!(paths[1].locations.len(), 3);
    assert_eq!(paths[1].bits.len(), 3);
    let uri = DocumentUri::new("untitled:syl/design");
    for line in [2, 3, 4] {
        let text = CHAIN.lines().nth(line).unwrap();
        let cursor = SourcePosition::new(line, text.find('q').unwrap());
        assert_eq!(index.signals_at(&uri, cursor), ["Top.a.q", "Top.b.q"]);
    }
    let position = SourcePosition::new(9, 9);
    assert_eq!(index.signals_at(&uri, position), ["Top.b"]);
}

#[test]
fn generated_inline_parents_keep_bound_indices_and_static_guards() {
    let source = r#"
cell Leaf(clk: in Clock, i: in Bit) -> y: Bit { reg q: Bit next q := i y := q }
cell Wrap(clk: in Clock, i: in Bit) -> y: Bit { let sub = place Leaf(clk, i) y := sub }
cell Top<N: nat = 2, ENABLE: bool = true,>(clk: in Clock, i: in [N] Bit) -> y: [N] Bit {
    if ENABLE {
        let wraps = for j in 0..N { inplace Wrap(clk, i[j]) }
    }
    y := i
}"#;
    let snapshot = snapshot(source);
    let index = index(&snapshot, "Top");
    let report = inspect(&index, None);
    assert_eq!(report.hierarchy[0].parameters["N"], ParamValue::Nat(2));
    for n in 0..2 {
        let parent = format!("Top.gen_if_0.wraps[{n}]");
        let path = format!("{parent}.sub");
        let child = report
            .hierarchy
            .iter()
            .find(|h| h.id.ends_with(&format!("wraps[{n}].sub")))
            .unwrap();
        assert_eq!(child.parent.as_deref(), Some(parent.as_str()));
        assert_eq!(child.id, path);
        let input = signal(&report, &format!("{path}.i"));
        let selection = input.drivers[0].related_bits.unwrap();
        assert_eq!((selection.low, selection.high), (n, n));
        assert_eq!(
            signal(&report, &format!("{path}.q")).latency.cycles,
            Some(1)
        );
    }
    let overrides = Bindings::from([
        ("N".into(), ParamValue::Nat(3)),
        ("ENABLE".into(), ParamValue::Bool(false)),
    ]);
    let disabled = HardwareIndex::with_parameters(
        &snapshot,
        None,
        Some("Top"),
        &overrides,
        &CancellationToken::new(),
    )
    .unwrap();
    let report = inspect(&disabled, None);
    assert_eq!(report.hierarchy.len(), 1);
    assert_eq!(signal(&report, "Top.y").width, 3);
}

#[test]
fn cdc_channels_and_actual_sampling_edges_keep_both_clocks() {
    let snapshot = snapshot(include_str!("../../../../examples/std/cdc.syl"));
    let index = index(&snapshot, "PulseSynchronizer");
    let report = inspect(&index, None);
    let contract = report
        .cdc_edges
        .iter()
        .find(|edge| edge.kind == CrossingKind::TwoFlopSync)
        .unwrap();
    assert_eq!(contract.evidence, CrossingEvidence::CheckedSource);
    assert_eq!(contract.from, "PulseSynchronizer.synced.async_in");
    assert_eq!(contract.to, "PulseSynchronizer.synced.sync_out");
    assert_eq!(
        contract.source_clock.as_deref(),
        Some("PulseSynchronizer.src_clk")
    );
    assert_eq!(contract.destination_clock, "PulseSynchronizer.dst_clk");
    let sample = report
        .cdc_edges
        .iter()
        .find(|edge| edge.kind == CrossingKind::Sample)
        .unwrap();
    assert_eq!(sample.to, "PulseSynchronizer.synced.stage1");
    assert_eq!(sample.destination_clock, "PulseSynchronizer.dst_clk");
    let dest = signal(&report, "PulseSynchronizer.synced.sync_out");
    assert_eq!(dest.latency.reason, Some(LatencyReason::ClockCrossing));
    assert_eq!(dest.clocks, ["PulseSynchronizer.dst_clk"]);
    let toggle = signal(&report, "PulseSynchronizer.toggle");
    assert_eq!(toggle.latency.reason, Some(LatencyReason::Feedback));
}

#[test]
fn slice_projection_does_not_create_a_cycle_or_read_an_unrelated_bit() {
    let source = "cell Top(x: in Bit) -> y: Bit {
        signal bits: UInt<2>
        bits[0] := x
        bits[1] := bits[0]
        y := bits[1]
    }";
    let index = index(&snapshot(source), "Top");
    let report = inspect(&index, Some("y"));
    assert_eq!(report.signals[0].latency.cycles, Some(0));
    let upstream = &report.paths[0];
    assert_eq!(upstream.direction, Direction::Upstream);
    assert_eq!(upstream.stop, PathStop::Input);
    assert_eq!(upstream.signals, ["Top.y", "Top.bits", "Top.bits", "Top.x"]);
    assert_eq!(upstream.bits[1].low, 1);
    assert_eq!(upstream.bits[2].low, 0);
}

#[test]
fn latency_distinguishes_mixed_depth_memory_and_feedback() {
    let source =
        "cell Top(clk:in Clock, i:in Bit, idx:in UInt<1>, a:out Bit, b:out Bit, c:out Bit) {
        reg q:Bit
        next q := i
        a := q xor i
        mem bus: [2] Bit
        mem_write(bus, clk, i, idx, i)
        mem_read_sync(bus, clk, i, idx, b)
        reg hold:Bit
        next hold := hold xor i
        c := hold
    }";
    let index = index(&snapshot(source), "Top");
    let report = inspect(&index, None);
    for (id, reason) in [
        ("Top.a", LatencyReason::MixedDepth),
        ("Top.b", LatencyReason::Memory),
        ("Top.c", LatencyReason::Feedback),
    ] {
        let item = signal(&report, id);
        assert_eq!(item.latency.cycles, None);
        assert_eq!(item.latency.reason, Some(reason));
    }
    let read = signal(&report, "Top.b");
    assert_eq!(signal(&report, "Top.bus").depth, Some(2));
    assert_eq!(read.clocks, ["Top.clk"]);
    let selected = inspect(&index, Some("b"));
    assert_eq!(selected.paths[0].stop, PathStop::Memory);
    let read = signal(&report, selected.paths[0].signals.last().unwrap());
    assert!(
        read.drivers
            .iter()
            .any(|d| d.role == Role::Address && d.signal.as_deref() == Some("Top.idx"))
    );
    assert!(
        read.drivers
            .iter()
            .any(|d| d.kind == EdgeKind::MemoryRead && d.signal.as_deref() == Some("Top.bus"))
    );
}

#[test]
fn all_requests_honor_bounds_and_pre_cancelled_tokens() {
    let snapshot = snapshot(CHAIN);
    let token = CancellationToken::new();
    let index = index(&snapshot, "Top");
    let mut options = InspectOptions {
        signal: Some("y".to_owned()),
        max_depth: 1,
        ..Default::default()
    };
    let shallow = index.inspect(&options, &token).unwrap();
    assert!(shallow.truncated);
    assert_eq!(shallow.paths[0].stop, PathStop::DepthLimit);
    assert_eq!(shallow.paths[0].signals, ["Top.y", "Top.b"]);
    options.max_depth = 32;
    options.max_paths = 1;
    let bounded = index.inspect(&options, &token).unwrap();
    assert!(bounded.truncated);
    assert_eq!(bounded.paths.len(), 1);
    options.max_paths = 0;
    assert!(matches!(
        index.inspect(&options, &token),
        Err(HardwareError::InvalidLimit { .. })
    ));
    token.cancel();
    assert_eq!(
        index.inspect(&options, &token),
        Err(HardwareError::Cancelled)
    );
    assert_eq!(
        HardwareIndex::build(&snapshot, None, &token).unwrap_err(),
        HardwareError::Cancelled
    );
}

#[test]
fn a_uri_query_isolates_unrelated_errors_and_keeps_the_requested_overlay() {
    let mut host = AnalysisHost::new();
    let broken = DocumentUri::new("untitled:syl/broken");
    let valid = DocumentUri::new("untitled:syl/design");
    host.open_document(
        broken.clone(),
        "cell Broken(".into(),
        DocumentVersion::new(1),
    );
    host.open_document(valid.clone(), CHAIN.into(), DocumentVersion::new(1));
    let first = host.snapshot().unwrap();
    let token = CancellationToken::new();
    assert_eq!(
        HardwareIndex::build(&first, Some("Top"), &token).unwrap_err(),
        HardwareError::Unavailable
    );
    assert_eq!(
        HardwareIndex::for_uri(&first, &broken, None, &token).unwrap_err(),
        HardwareError::Unavailable
    );
    let query = |snapshot: &AnalysisSnapshot| {
        let index = HardwareIndex::for_uri(snapshot, &valid, None, &token).unwrap();
        inspect(&index, Some("y")).signals[0].latency.cycles
    };
    assert_eq!(query(&first), Some(2));
    host.update_document(&valid, CHAIN.replace("y := b", "y := i"))
        .unwrap();
    let updated = host.snapshot().unwrap();
    assert_eq!(query(&updated), Some(0));
    assert_eq!(query(&first), Some(2));
    assert_eq!(first.execution_count("workspace_elaboration("), 0);
}

#[test]
fn top_and_signal_selection_errors_are_typed_and_sorted() {
    let source = "cell B(i: in Bit) -> o: Bit { o := i }
                  cell A(i: in Bit) -> o: Bit { o := i }";
    let snapshot = snapshot(source);
    let token = CancellationToken::new();
    assert_eq!(
        HardwareIndex::build(&snapshot, None, &token).unwrap_err(),
        HardwareError::AmbiguousTop {
            candidates: vec!["design.A".into(), "design.B".into()]
        }
    );
    assert_eq!(
        HardwareIndex::build(&snapshot, Some("C"), &token).unwrap_err(),
        HardwareError::UnknownTop { name: "C".into() }
    );
    let index = index(&snapshot, "design.A");
    assert_eq!(
        inspect(&index, Some("i")).selected.as_deref(),
        Some("design.A.i")
    );
    assert_eq!(
        index.inspect(
            &InspectOptions {
                signal: Some("B.i".into()),
                ..Default::default()
            },
            &token
        ),
        Err(HardwareError::UnknownSignal { name: "B.i".into() })
    );
}

#[test]
fn memory_initialization_and_lane_masks_retain_distinct_uses() {
    let source = "cell Top(clk:in Clock, en:in Bit, mask:in UInt<2>,
                             data:in UInt<16>, addr:in UInt<1>) -> out_data: UInt<16> {
        mem ram:[2] UInt<16> = [0x0,0x1234]
        mem_write_masked(ram, clk, en, mask, addr, data)
        mem_read_sync(ram, clk, en, addr, out_data)
    }";
    let index = index(&snapshot(source), "Top");
    let report = inspect(&index, None);
    let ram = signal(&report, "Top.ram");
    assert!(
        ram.drivers
            .iter()
            .any(|edge| edge.kind == EdgeKind::MemoryInit && edge.signal.is_none())
    );
    assert!(
        ram.drivers
            .iter()
            .any(|edge| edge.kind == EdgeKind::MemoryWrite
                && edge.role == Role::Mask
                && edge.signal.as_deref() == Some("Top.mask"))
    );
}

#[test]
fn generated_inline_registers_navigate_to_each_concrete_lane_and_runtime_address() {
    let source = "cell Item(clk:in Clock, i:in Bit) -> y:Bit {
    reg q:Bit
    next q := i
    y := q
}
cell Top<N:nat=2,>(clk:in Clock, data:in [N]Bit, bits:in [2]Bit, k:in UInt<1>) -> y:Bit {
    let lanes = for j in 0..N { inplace Item(clk, data[j]) }
    let chosen = inplace Item(clk,bits[k])
    y := chosen
}";
    let index = index(&snapshot(source), "Top");
    let uri = DocumentUri::new("untitled:syl/design");
    let ids = ["Top.chosen.q", "Top.lanes[0].q", "Top.lanes[1].q"];
    assert_eq!(index.signals_at(&uri, SourcePosition::new(1, 8)), ids);
    assert_eq!(index.signals_at(&uri, SourcePosition::new(2, 9)), ids);
    let report = inspect(&index, None);
    for n in 0..2 {
        let q = signal(&report, &format!("Top.lanes[{n}].q"));
        assert_eq!(q.latency.cycles, Some(1));
        let driver = q.drivers.iter().find(|d| d.role == Role::Data).unwrap();
        assert_eq!(driver.signal.as_deref(), Some("Top.data"));
        let bits = driver.related_bits.unwrap();
        assert_eq!((bits.low, bits.high, bits.dynamic), (n, n, false));
    }
    let q = signal(&report, "Top.chosen.q");
    assert_eq!(q.latency.reason, Some(LatencyReason::DynamicSelection));
    assert!(
        q.drivers
            .iter()
            .any(|d| d.role == Role::Address && d.signal.as_deref() == Some("Top.k"))
    );
    assert!(
        q.drivers
            .iter()
            .any(|d| d.signal.as_deref() == Some("Top.bits")
                && d.related_bits.is_some_and(|b| b.dynamic))
    );
}

#[test]
fn folded_lexical_shadows_retain_both_sources_and_distinct_consumers() {
    let source = "cell Alias(x:in Bit,y:out Bit,z:out Bit) {
    signal p:Bit := x
    let orig = p
    if true {
        signal p:Bit := not x
        y := orig
        z := p
    }
}";
    let index = index(&snapshot(source), "Alias");
    let report = inspect(&index, None);
    let uri = DocumentUri::new("untitled:syl/design");
    for (line, column, path, output) in [
        (1, 11, "Alias.p", "Alias.y"),
        (4, 15, "Alias.$local.p", "Alias.z"),
    ] {
        assert_eq!(
            index.signals_at(&uri, SourcePosition::new(line, column)),
            [path]
        );
        let net = signal(&report, path);
        assert!(
            net.consumers
                .iter()
                .any(|d| d.signal.as_deref() == Some(output))
        );
    }
}

#[test]
fn high_fan_in_keeps_all_direct_drivers_and_bounds_enumerated_paths() {
    let source = "cell Link(x:in Bit,y:out Bit) { y := x }
        cell Top<W:nat=2048,>(bits:in [W]Bit) -> y:[W]Bit {
            let lanes = for i in 0..W { inplace Link(bits[i], y[i]) }
        }";
    let index = index(&snapshot(source), "Top");
    let options = InspectOptions {
        signal: Some("y".into()),
        max_paths: 4,
        ..Default::default()
    };
    let result = index.inspect(&options, &CancellationToken::new()).unwrap();
    assert!(result.truncated);
    assert_eq!(result.paths.len(), 4);
    assert_eq!(signal(&result, "Top.y").drivers.len(), 2048);
    assert_eq!(result.paths[0].stop, PathStop::Input);
    assert_eq!(result.paths[1].stop, PathStop::Output);
}

#[test]
fn traversal_stops_on_a_repeated_endpoint_in_each_direction() {
    // The compiler rejects combinational loops. Exercise the traversal guard on
    // an isolated graph so its behavior does not rely on a compiler failure.
    let mut graph = index(
        &snapshot("cell Top(i:in Bit)->y:Bit{signal a:Bit:=i y:=a}"),
        "Top",
    )
    .graph;
    let id = graph.ids["Top.a"];
    let value = graph.whole(id);
    graph
        .connect(super::graph::Edge {
            from: Some(value),
            to: Some(value),
            kind: EdgeKind::Continuous,
            role: Role::Data,
            site: 0,
            aligned: true,
        })
        .unwrap();
    let (paths, truncated) = super::paths::enumerate(
        &graph,
        id,
        &InspectOptions::default(),
        &CancellationToken::new(),
    )
    .unwrap();
    assert!(!truncated);
    for direction in [Direction::Upstream, Direction::Downstream] {
        let cycle = paths
            .iter()
            .find(|p| p.direction == direction && p.stop == PathStop::Cycle)
            .unwrap();
        assert_eq!(cycle.signals, ["Top.a", "Top.a"]);
        assert_eq!(cycle.bits, [value.bits, value.bits]);
    }
}

#[path = "focus_tests.rs"]
mod focus_tests;

#[path = "pages_tests.rs"]
mod pages_tests;
