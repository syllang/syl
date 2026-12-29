use syl_sema::{SemanticOutput, SemanticSession};
use syl_syntax::SourceParser;

const FLOW: &str = "E_MIDDLE_PIPELINE_FLOW_MISMATCH";
const LATENCY: &str = "E_MIDDLE_PIPELINE_LATENCY_MISMATCH";
const INVALID: &str = "E_MIDDLE_INVALID_PIPELINE";
const UNSUPPORTED: &str = "E_MIDDLE_PIPELINE_UNSUPPORTED";

const ATTR: &str = "@pipeline(bus, available, delayed, valid, 2, pause, purge)";
const BODY: &str = "cell Buffer<D:Domain>(
    clk:in Clock<D>, rst:in Reset<D>, alt:in Reset<D>,
    bus:in UInt<8>, available:in Bit, other:in Bit,
    pause:in Bit, purge:in Bit, valid:out Bit,
) -> delayed: UInt<8> {
    reg p0: UInt<8> reset(rst,0)
    reg p1: UInt<8> reset(rst,0)
    reg v0: Bit reset(rst,0)
    reg v1: Bit reset(rst,0)
    let advance = not pause
    signal frozen: Bit := pause
    next p0 := select priority { frozen => p0, default => bus }
    next p1 := select priority { advance => p0, default => p1 }
    next v0 := select priority { purge => 0, pause => v0, default => available }
    next v1 := select priority { purge => 0, advance => v0, default => v1 }
    let visible = p1
    delayed := visible
    valid := v1
}";

fn source() -> String {
    format!("{ATTR}\n{BODY}")
}

fn check(source: &str) -> SemanticOutput {
    let ast = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[ast]).check()
}

fn checked(source: &str) -> SemanticOutput {
    let output = check(source);
    assert!(
        output.diagnostics().is_empty(),
        "{source}\n{:?}",
        output.diagnostics()
    );
    output
}

fn rejects(source: &str, code: &str) -> syl_span::Diagnostic {
    let output = check(source);
    let issues = output.diagnostics();
    assert_eq!(issues.len(), 1, "{source}\n{issues:?}");
    assert_eq!(
        issues[0].code.as_deref(),
        Some(code),
        "{source}\n{issues:?}"
    );
    assert!(issues[0].span.start < issues[0].span.end && issues[0].span.end <= source.len());
    issues[0].clone()
}

#[test]
fn pairs_registers_in_forward_order_and_resolves_controls_by_identity() {
    let output = checked(&source());
    let design = output.tir().unwrap().design();
    let paths = design.pipelines().unwrap();
    assert_eq!(paths, design.pipelines().unwrap());
    assert_eq!(paths.len(), 1);
    let path = &paths[0];
    let name = |id| design.hir().local(id).unwrap().name.as_str();
    assert_eq!(path.latency(), 2);
    assert_eq!(
        (name(path.payload_in), name(path.payload_out)),
        ("bus", "delayed")
    );
    assert_eq!(
        (name(path.valid_in), name(path.valid_out)),
        ("available", "valid")
    );
    assert_eq!(
        (name(path.stall.unwrap()), name(path.flush.unwrap())),
        ("pause", "purge")
    );
    assert_eq!((name(path.clock), name(path.reset)), ("clk", "rst"));
    assert_eq!(
        path.stages
            .iter()
            .map(|s| (name(s.payload), name(s.valid)))
            .collect::<Vec<_>>(),
        [("p0", "v0"), ("p1", "v1")]
    );
    assert!(design.state_machines().unwrap().is_empty());
}

#[test]
fn free_running_generic_delay_without_stall_or_flush() {
    let out = checked("@pipeline(input_word, active, result, ready, 1)
        cell T<X>(c:in Clock, r:in Reset, input_word:in X, active:in Bit, result:out X, ready:out Bit) {
            reg data:X reset(r,zero<X>()) reg full:Bit reset(r,0)
            next data := input_word next full := active
            result := data ready := full
        }");
    let paths = out.tir().unwrap().design().pipelines().unwrap();
    assert_eq!(
        (paths[0].stall, paths[0].flush, paths[0].latency()),
        (None, None, 1)
    );
}

#[test]
fn mismatched_paths_include_both_counts_and_relevant_ports() {
    let s = source().replace("valid := v1", "valid := v0");
    let d = rejects(&s, LATENCY);
    assert_eq!(&s[d.span.start..d.span.end], "2");
    assert!(d.message.contains("payload crosses 2") && d.message.contains("valid crosses 1"));
    assert_eq!(d.related.len(), 2);
    assert_eq!(
        d.related
            .iter()
            .map(|r| &s[r.span.start..r.span.end])
            .collect::<Vec<_>>(),
        ["delayed", "valid"]
    );
    rejects(&source().replace("valid, 2", "valid, 3"), LATENCY);
    rejects(
        &source().replace("delayed := visible", "delayed := bus"),
        LATENCY,
    );
    rejects(
        &source().replace("advance => p0", "advance => bus"),
        LATENCY,
    );
}

#[test]
fn stall_and_flush_must_cover_every_lane_and_flush_has_priority() {
    for (before, after) in [
        ("frozen => p0", "other => p0"),
        ("frozen => p0", "frozen => p1"),
        ("purge => 0, pause => v0", "pause => v0, purge => 0"),
        ("purge => 0, advance => v0", "advance => v0"),
        ("purge => 0, pause => v0", "purge => 1, pause => v0"),
        ("purge => 0, advance => v0", "purge => 0, other => v0"),
        ("default => available", "default => other"),
        ("advance => p0", "advance => p1"),
        ("select priority { purge", "select unique { purge"),
    ] {
        rejects(&source().replace(before, after), FLOW);
    }
    checked(&source().replace("frozen => p0", "purge => 0, frozen => p0"));
    checked(&source().replace("frozen => p0", "purge => p0, frozen => p0"));
}

#[test]
fn reset_source_and_valid_reset_values_are_checked() {
    rejects(
        &source().replace("v1: Bit reset(rst,0)", "v1: Bit reset(alt,0)"),
        FLOW,
    );
    rejects(
        &source().replace("v0: Bit reset(rst,0)", "v0: Bit reset(rst,1)"),
        FLOW,
    );
    rejects(
        &source().replace("p1: UInt<8> reset(rst,0)", "p1: UInt<8>"),
        FLOW,
    );
    rejects(
        &source().replace("clk:in Clock<D>", "clk:in Clock<D>, b:in Clock<D>"),
        FLOW,
    );
    checked(&source().replace("v0: Bit reset(rst,0)", "v0: Bit reset(rst,zero<Bit>())"));
}

#[test]
fn unsupported_transforms_and_generated_drivers_are_never_assigned_a_delay() {
    let transformed = source().replace("default => bus", "default => bus + 1");
    rejects(&transformed, UNSUPPORTED);
    let plain = checked(&transformed.replace(ATTR, ""));
    assert!(
        plain
            .tir()
            .unwrap()
            .design()
            .pipelines()
            .unwrap()
            .is_empty()
    );
    let conditional = source()
        .replace("<D:Domain>", "<A:bool,D:Domain>")
        .replace("valid := v1", "if A {valid := v1} else {valid := v0}");
    rejects(&conditional, UNSUPPORTED);
    rejects(
        &source().replace("valid := v1", "valid := v1 valid := v0"),
        UNSUPPORTED,
    );
}

#[test]
fn names_roles_and_latency_are_explicit() {
    for replacement in [
        "@pipeline",
        "@pipeline(bus, available, delayed, valid, 2, pause)",
        "@pipeline(bus, available, delayed, valid, 0, pause, purge)",
        "@pipeline(bus, available, delayed, valid, other, pause, purge)",
        "@pipeline(bus, available, delayed, valid, 2, pause, pause)",
        "@pipeline(bus, bus, delayed, valid, 2, pause, purge)",
        "@pipeline(delayed, available, bus, valid, 2, pause, purge)",
        "@pipeline(bus, available, delayed, valid, 2, clk, purge)",
        "@pipeline(bus, available, delayed, missing, 2, pause, purge)",
    ] {
        rejects(&source().replace(ATTR, replacement), INVALID);
    }
    rejects(&format!("{ATTR} {}", source()), INVALID);
    assert!(
        SourceParser::new(&format!("{ATTR} extern cell T()"))
            .parse_file()
            .is_err()
    );
}

#[test]
fn active_low_reset_mode_is_checked_against_the_port_not_spelling() {
    let active_low = source().replace("rst:in Reset<D>", "rst:in Reset<D,Async,ActiveLow>");
    checked(&active_low.replace(
        "v1: Bit reset(rst,0)",
        "v1: Bit reset(rst,0,async,active_low)",
    ));
    rejects(
        &active_low.replace("reset(rst,0)", "reset(rst,0,sync,active_low)"),
        FLOW,
    );
    rejects(
        &active_low.replace("reset(rst,0)", "reset(rst,0,async,active_high)"),
        FLOW,
    );
}

#[test]
fn independent_metadata_paths_can_share_one_valid_chain() {
    let src = "@pipeline(tag, present, out_tag, valid, 1)
        @pipeline(data, present, out_data, valid, 1)
        cell Shared(clk:in Clock,rst:in Reset,tag:in UInt<2>,data:in UInt<8>,present:in Bit,
                    out_tag:out UInt<2>,out_data:out UInt<8>,valid:out Bit) {
            reg t:UInt<2> reset(rst,0)
            reg d:UInt<8> reset(rst,0)
            reg v:Bit reset(rst,0)
            next t:=tag next d:=data next v:=present
            out_tag:=t out_data:=d valid:=v
        }";
    let out = checked(src);
    let paths = out.tir().unwrap().design().pipelines().unwrap();
    assert_eq!(paths.len(), 2);
    assert_ne!(paths[0].stages[0].payload, paths[1].stages[0].payload);
    assert_eq!(paths[0].stages[0].valid, paths[1].stages[0].valid);
    rejects(&src.replace("out_tag:=t", "out_tag:=tag"), LATENCY);
}
