//! Native composition uses the same ordinary places, driver checks and DRC
//! for whole-design and per-cell builds.
use syl_elab::{HardwareCompiler, assembly::freeze};
use syl_sema::{SemanticSession, TirAnalysis};
use syl_span::SourceId;
use syl_syntax::SourceParser;

fn analyze(source: &str) -> TirAnalysis {
    let ast = SourceParser::new_in(source, SourceId::new(9))
        .parse_file()
        .unwrap();
    SemanticSession::new(&[ast])
        .resolve_hir()
        .unwrap()
        .check_tir()
        .unwrap()
}

const FIXTURE: &str = r#"
cell Child<N:nat>(x: in UInt<N>, y: out UInt<N>) {
    y := x
}
@assembly()
@request(result, y)
@offer(data, x)
@offer(result, forwarded)
@request(data, payload)
@depends(result, data)
cell Top(x: in UInt<8>, y: out UInt<8>) {
    signal payload: UInt<8>
    signal forwarded: UInt<8>
    let child = place Child<8>(x: payload, y: forwarded)
}
"#;

#[test]
fn frozen_drives_survive_module_queries_and_ordinary_place() {
    let tir = analyze(FIXTURE);
    let compiler = HardwareCompiler::new();
    let full = compiler.output_for_tir(&tir);
    assert!(full.diagnostics().is_empty(), "{:?}", full.diagnostics());
    let consts = compiler.const_mir_stage(&tir).unwrap();
    let maps = compiler.map_ir_stage(&tir).unwrap();
    let build = |name: &str| {
        compiler
            .module_eir_stage(&tir, &consts, &maps, &["file0".into(), name.into()])
            .unwrap()
    };
    let top = build("Top");
    let child = build("Child");
    assert!(top.contains_instance("Child", "child_inst"));
    let split = compiler.output_from_modules(&[&child, &top], &|| false);
    assert!(split.diagnostics().is_empty(), "{:?}", split.diagnostics());
    let bindings = full.metadata().unwrap().bindings();
    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings, split.metadata().unwrap().bindings());
    assert_eq!(bindings, freeze(tir.design(), None).unwrap());
    for edge in bindings {
        assert_eq!(&FIXTURE[edge.offer.start..edge.offer.end], edge.src);
        assert_eq!(&FIXTURE[edge.request.start..edge.request.end], edge.dst);
    }
    assert_eq!(
        full.hwir().unwrap().debug_dump(),
        split.hwir().unwrap().debug_dump()
    );
}

#[test]
fn invalid_policy_fails_before_build_at_both_ends() {
    for (attrs, reason) in [
        ("@request(bus, y)", "no provider"),
        (
            "@offer(bus, x) @offer(bus, z) @request(bus, y)",
            "ambiguous",
        ),
        (
            "@offer(bus, x) @request(bus, y) @request(bus, w)",
            "capacity",
        ),
        ("@offer(bus, x) @request(bus, z)", "direction"),
        ("@offer(bus, y) @request(bus, w)", "direction"),
        ("@offer(bus, x) @request(bus, wide)", "type or domain"),
        (
            "@offer(bus, x) @depends(bus, missing)",
            "unknown dependency",
        ),
        (
            "@offer(a, x) @offer(b, z) @depends(a,b) @depends(b,a)",
            "dependency cycle",
        ),
        ("@offer(a, missing)", "unknown endpoint"),
    ] {
        let src = format!(
            "@assembly() {attrs} cell Top(x:in Bit,z:in Bit,y:out Bit,w:out Bit,wide:out UInt<8>) {{}}"
        );
        let tir = analyze(&src);
        let compiler = HardwareCompiler::new();
        let full = compiler.output_for_tir(&tir);
        assert!(full.eir_build().is_none());
        let err = &full.diagnostics()[0];
        assert!(err.message.contains(reason), "{src}: {err:?}");
        assert!(!err.related.is_empty());
        assert_eq!(err.code.as_deref(), Some("E_MIDDLE_INVALID_ASSEMBLY"));
        let split = compiler
            .module_eir_stage(
                &tir,
                full.const_mir().unwrap(),
                full.map_ir().unwrap(),
                &["file0".into(), "Top".into()],
            )
            .unwrap_err();
        assert_eq!(split.diagnostic(), err);
    }
}

#[test]
fn topology_is_static_and_strictly_scoped() {
    for (attrs, reason) in [
        ("@assembly @offer(bus,x,x,1)", "static unsigned"),
        ("@assembly @offer(bus,x,1,x)", "static unsigned"),
        ("@assembly @offer(bus,x,0,0)", "zero offer"),
        ("@assembly @offer(bus,x,1)", "arguments"),
        ("@offer(bus,x)", "declare @assembly"),
        ("@assembly @assembly", "duplicate"),
    ] {
        let tir = analyze(&format!("{attrs} cell Top(x:in Bit,y:out Bit) {{y:=x}}"));
        let err = freeze(tir.design(), None).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
    let tir = analyze(
        "@assembly @offer(bus, a) @request(bus, b) cell Top<A: Domain, B: Domain>(a:in Clock<A>, b:out Clock<B>) {}",
    );
    assert!(
        freeze(tir.design(), None)
            .unwrap_err()
            .to_string()
            .contains("domain")
    );
}

#[test]
fn no_drive_bypasses_ordinary_checks() {
    let tir = analyze("@assembly @offer(k,x) @request(k,y) cell Top(x:in Bit,y:out Bit) {y:=0}");
    let full = HardwareCompiler::new().output_for_tir(&tir);
    assert!(full.eir_build().is_some());
    assert!(full.hwir().is_none());
    assert!(!full.diagnostics().is_empty());
}

#[test]
fn rank_capacity_and_isolation_do_not_depend_on_registration_order() {
    let attrs = [
        "@assembly",
        "@offer(k,x,2,3)",
        "@offer(k,z,2,1)",
        "@request(k,y)",
        "@request(k,w)",
    ];
    for shift in 0..5 {
        let mut rows = attrs;
        rows.rotate_left(shift);
        let src = format!(
            "{} cell Top(x:in Bit,z:in Bit,y:out Bit,w:out Bit) {{}} @assembly @offer(k,x) @request(k,y) cell Other(x:in Bit, y:out Bit) {{}}",
            rows.join(" ")
        );
        let tir = analyze(&src);
        let compiler = HardwareCompiler::new();
        let full = compiler.output_for_tir(&tir);
        assert!(full.diagnostics().is_empty(), "{:?}", full.diagnostics());
        let pairs: Vec<_> = full
            .metadata()
            .unwrap()
            .bindings()
            .iter()
            .map(|b| (b.src.as_str(), b.dst.as_str()))
            .collect();
        assert_eq!(pairs, [("x", "y"), ("z", "w"), ("z", "y")]);
    }
}

#[test]
fn cancellation_during_freeze_does_not_publish_a_partial_plan() {
    let tir = analyze(FIXTURE);
    let calls = std::cell::Cell::new(0);
    let cancelled = || {
        calls.set(calls.get() + 1);
        calls.get() == 5
    };
    let out = HardwareCompiler::new().output_for_tir_with_token(&tir, &cancelled);
    assert!(out.map_ir().is_some());
    assert!(out.eir_build().is_none());
    assert!(out.diagnostics().is_empty());
}

#[test]
fn a_root_is_an_explicit_instance_boundary() {
    let tir = analyze(
        "@assembly @offer(k,x) @request(k,y) cell Unit(x:in Bit,y:out Bit) {} cell Top(a:in Bit,b:out Bit) {inplace Unit(x:a,y:b)}",
    );
    let out = HardwareCompiler::new().output_for_tir(&tir);
    assert!(out.diagnostics()[0].message.contains("use place"));
    assert!(out.hwir().is_none());
}

#[test]
fn installed_signature_resolves_named_and_positional_actuals() {
    let src = FIXTURE
        .replace("result, forwarded", "result, child.y")
        .replace("data, payload", "data, child.x");
    for call in [
        src.clone(),
        src.replace("x: payload, y: forwarded", "payload, forwarded"),
    ] {
        let tir = analyze(&call);
        let full = HardwareCompiler::new().output_for_tir(&tir);
        assert!(full.diagnostics().is_empty(), "{:?}", full.diagnostics());
        let edges = full.metadata().unwrap().bindings();
        assert_eq!(edges[0].dst, "child.x");
        assert_eq!(edges[1].src, "child.y");
    }
    for (bad, reason) in [
        ("child.x", "wrong direction"),
        ("child.unknown", "unknown port"),
        ("missing.y", "unknown installation"),
    ] {
        let tir = analyze(&src.replace("child.y", bad));
        let err = freeze(tir.design(), None).unwrap_err();
        assert!(err.diagnostic().message.contains(reason), "{err}");
        assert!(!err.diagnostic().related.is_empty());
    }
}

#[test]
fn static_policy_selects_a_capable_offer_and_explains_alternatives() {
    let src = r#"
struct Policy { capacity: nat, rank: nat }
const pair = Policy { capacity: 1 + 1, rank: 3 }
@assembly
@offer(k, narrow, 2, 0)
@offer(k, small, 1, 2)
@offer(k, backup, 2, 5)
@offer(k, chosen, pair)
@request(k, y)
@request(k, z)
cell Top(narrow:in Bit,small:in UInt<8>,backup:in UInt<8>,chosen:in UInt<8>,y:out UInt<8>,z:out UInt<8>) {}
"#;
    let tir = analyze(src);
    let edges = freeze(tir.design(), None).unwrap();
    assert_eq!(edges.len(), 2);
    for edge in edges {
        assert_eq!(edge.src, "chosen");
        assert_eq!((edge.capacity, edge.priority), (2, 3));
        assert_eq!(
            edge.rejected,
            [
                "narrow: type or domain mismatch",
                "small: capacity 1 below 2",
                "backup: priority 5 after 3"
            ]
        );
    }
}

#[test]
fn policy_types_are_nominal_within_each_service() {
    let src = r#"
struct One { capacity: nat, rank: nat }
struct Two { capacity: nat, rank: nat }
const primary = One { capacity: 2, rank: 0 }
const fallback = Two { capacity: 2, rank: 1 }
@assembly
@offer(a, first, primary)
@offer(a, second, fallback)
@request(a, y)
cell Top(first:in Bit,second:in Bit,y:out Bit) {}
"#;
    let err = freeze(analyze(src).design(), None).unwrap_err();
    assert!(err.diagnostic().message.contains("non-generic struct type"));
    assert_eq!(err.diagnostic().related.len(), 1);
    let other = src.replace("a, second", "b, second");
    assert_eq!(
        freeze(analyze(&other).design(), None).unwrap()[0].src,
        "first"
    );
}

#[test]
fn a_trailing_place_still_consumes_an_installation() {
    let tir = analyze("@assembly cell Unit(x:in Bit) {place Unit(x:x)}");
    let err = freeze(tir.design(), None).unwrap_err();
    assert!(err.diagnostic().message.contains("recursive placement"));
    assert_eq!(err.diagnostic().related.len(), 1);
}

#[test]
fn partition_reads_map_bodies_and_reports_a_witness() {
    let source = r#"
map red(x:UInt<8>) -> Bit = (x and 0xf0) eq 0x20
map blue(x:UInt<8>) -> Bit = (x and 0x3c) eq 0x10
@assembly
@partition(color, 2)
@disjoint(color, red)
@disjoint(color, blue)
cell Pair(x:in UInt<8>,y:out Bit) { y:=red(x) or blue(x) }
"#;
    assert!(freeze(analyze(source).design(), None).unwrap().is_empty());
    let bad = source.replace("eq 0x10", "eq 0x24");
    let err = freeze(analyze(&bad).design(), None).unwrap_err();
    assert!(
        err.diagnostic().message.contains("both match 0x24"),
        "{err}"
    );
    assert_eq!(err.diagnostic().related.len(), 3);
    let incomplete = bad.replace("@disjoint(color, red)", "");
    assert!(
        freeze(analyze(&incomplete).design(), None)
            .unwrap_err()
            .to_string()
            .contains("expected 2")
    );
}

#[test]
fn partition_uses_actual_runtime_calls_including_conditional_drives() {
    let source = r#"
map red(x:UInt<8>) -> Bit = (x and 0xf0) eq 0x20
map blue(x:UInt<8>) -> Bit = (x and 0xf0) eq 0x10
map reserved(x:UInt<8>) -> Bit = ((x and 0xf0) eq 0) or ((x and 0xf0) eq 0xf0)
map route(x:UInt<8>) -> UInt<2> = select priority {
    red(x) => 1, blue(x) => 2, default => 0,
}
@assembly
@partition(color, word, reserved, 2)
@partition(actions, route, reserved, 2)
cell Pair<ON:bool=true>(word:in UInt<8>,y:out Bit) {
    signal a: Bit := red(word)
    signal b: Bit
    if ON { b:=blue(word) } else { b:=0 }
    y:=a or b
}
"#;
    assert!(freeze(analyze(source).design(), None).unwrap().is_empty());
    for (old, new, reason) in [
        ("blue(word)", "red(word)", "overlap"),
        ("blue(x) =>", "red(x) =>", "overlap"),
        ("blue(word)", "0", "expected 2 runtime"),
        ("blue(word)", "not red(word)", "direct predicate"),
        ("blue(x) => 2", "blue(x) => 1", "duplicate selector tag"),
    ] {
        let err = freeze(analyze(&source.replace(old, new)).design(), None).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
}

#[test]
fn shared_partition_namespace_allows_reuse_but_rejects_other_maps() {
    let src = r#"
map base(x:UInt<8>)->Bit = (x and 0xf0) eq 0
map separate(x:UInt<8>)->Bit = (x and 0xf0) eq 0
map red(x:UInt<8>)->Bit = (x and 0xf0) eq 0x20
map alias(x:UInt<8>)->Bit = (x and 0xff) eq 0x21
@assembly
@partition(a, i, base, 1)
@partition(b, j, base, 1)
cell Pair(i:in UInt<8>,j:in UInt<8>,x:out Bit,y:out Bit){
   x:=red(i)
   y:=red(j)
}
"#;
    freeze(analyze(src).design(), None).unwrap();
    let bad = src.replace("red(j)", "alias(j)");
    for err_src in [
        bad.clone(),
        src.replace("@assembly", "@assembly @disjoint(a, alias)"),
    ] {
        let err = freeze(analyze(&err_src).design(), None).unwrap_err();
        assert!(err.to_string().contains("both match 0x21"), "{err}");
    }
    let separate = bad.replace("j, base", "j, separate");
    freeze(analyze(&separate).design(), None).unwrap();
}
