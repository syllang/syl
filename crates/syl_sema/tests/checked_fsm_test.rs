use syl_sema::{SemanticOutput, SemanticSession, signature_stub_file};
use syl_syntax::SourceParser;

fn check(source: &str) -> SemanticOutput {
    let ast = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[ast]).check()
}

fn graph(source: &str) -> Vec<syl_sema::tir::StateMachine> {
    let output = check(source);
    assert!(
        output.diagnostics().is_empty(),
        "{source}\n{:?}",
        output.diagnostics()
    );
    output.tir().unwrap().design().state_machines().unwrap()
}

fn rejects(source: &str, code: &str) -> syl_span::Diagnostic {
    let output = check(source);
    let errors = output.diagnostics();
    assert_eq!(errors.len(), 1, "{source}\n{errors:?}");
    let error = &errors[0];
    assert_eq!(error.code.as_deref(), Some(code), "{source}\n{error:?}");
    assert!(error.span.start < error.span.end && error.span.end <= source.len());
    error.clone()
}

fn machine(arms: &str) -> String {
    format!("@layout(onehot) enum Phase {{Idle, Run, Stop}}
        @fsm(mode) cell Device(clk:in Clock, rst:in Reset, go:in Bit, external:in Phase) -> state:Phase {{
            reg mode:Phase reset(rst,Phase.Idle)
            next mode := match mode {{ {arms} }}
            state := mode
        }}")
}

const VALID: &str = ".Idle => Phase.Run, .Run => Phase.Stop, .Stop => Phase.Idle";
const INVALID: &str = "E_MIDDLE_INVALID_FSM";
const UNSUPPORTED: &str = "E_MIDDLE_FSM_UNSUPPORTED_TRANSITION";
const ILLEGAL: &str = "E_MIDDLE_FSM_ILLEGAL_STATE";

#[test]
fn builds_structural_edges_for_nested_guards_holds_and_aliases() {
    let src = machine(
        ".Idle => select priority { go => Phase.Run, default => mode },
        .Phase.Run => match go { 0 => mode, _ => Phase.Stop },
        .Stop => select { go => Phase.Idle, default => Phase.Idle }, _ => Phase.Run",
    )
    .replace(
        "next mode := match mode",
        "let current = mode let update = match (current)",
    )
    .replace("state := mode", "next mode := update state := mode");
    let output = check(&src);
    assert!(
        output.diagnostics().is_empty(),
        "{:?}",
        output.diagnostics()
    );
    let design = output.tir().unwrap().design();
    let graphs = design.state_machines().unwrap();
    assert_eq!(graphs, design.state_machines().unwrap());
    assert_eq!(graphs.len(), 1);
    let g = &graphs[0];
    assert_eq!(design.hir().local(g.register).unwrap().name, "mode");
    assert_eq!(design.hir().enums()[&g.enumeration].name, "Phase");
    assert_eq!(g.reset, "Idle");
    assert_eq!(g.recovery.as_deref(), Some("Run"));
    let edges: Vec<_> = g
        .transitions
        .iter()
        .map(|edge| {
            let token = &src[edge.span.start..edge.span.end];
            assert!(
                token == "mode" || token == format!("Phase.{}", edge.to),
                "{token}"
            );
            (edge.from.as_str(), edge.to.as_str())
        })
        .collect();
    assert_eq!(
        edges,
        [
            ("Idle", "Run"),
            ("Idle", "Idle"),
            ("Run", "Run"),
            ("Run", "Stop"),
            ("Stop", "Idle"),
        ]
    );
}

#[test]
fn wildcard_is_recovery_only_and_cannot_conceal_a_missing_state() {
    let src = machine(".Idle => Phase.Run, .Run => Phase.Idle, _ => Phase.Stop");
    let d = rejects(&src, "E_MIDDLE_FSM_MISSING_TRANSITION");
    assert_eq!(&src[d.span.start..d.span.end], "_");
    assert!(d.message.contains(".Stop"));
    assert_eq!(d.related.len(), 1);
    assert!(graph(&machine(VALID))[0].recovery.is_none());
}

#[test]
fn no_guard_independent_path_from_reset_rejects_disconnected_cycles() {
    let src = machine(".Idle => mode, .Run => Phase.Stop, .Stop => Phase.Run, _ => Phase.Run");
    let d = rejects(&src, "E_MIDDLE_FSM_UNREACHABLE_STATE");
    assert_eq!(&src[d.span.start..d.span.end], ".Run");
    assert_eq!(d.related.len(), 1);
    assert!(d.message.contains(".Idle"));
    assert!(graph(&src.replace("@fsm(mode)", "")).is_empty());
}

#[test]
fn unsupported_or_data_dependent_updates_do_not_imply_unreachability() {
    let src = machine(".Idle => external, .Run => mode, .Stop => mode");
    let d = rejects(&src, UNSUPPORTED);
    assert_eq!(&src[d.span.start..d.span.end], "external");
    assert!(graph(&src.replace("@fsm(mode)", "")).is_empty());
    rejects(
        &machine(VALID).replace("match mode", "match external"),
        UNSUPPORTED,
    );
    rejects(
        &machine(VALID).replace("next mode :=", "next mode := mode next mode :="),
        UNSUPPORTED,
    );
    rejects(
        &machine(VALID).replace(
            "next mode := match mode",
            "next mode := select {default => mode} let other = match mode",
        ),
        UNSUPPORTED,
    );
}

#[test]
fn illegal_reset_or_recovery_must_not_be_accepted_as_a_named_state() {
    let src = machine(VALID);
    rejects(
        &src.replace("reset(rst,Phase.Idle)", "reset(rst,external)"),
        ILLEGAL,
    );
    rejects(&machine(&format!("{VALID}, _ => mode")), ILLEGAL);
    rejects(
        &machine(&VALID.replace("Phase.Run", "zero<Phase>()")),
        ILLEGAL,
    );
    rejects(
        &src.replace("reset(rst,Phase.Idle)", "reset(rst,zero<Phase>())"),
        ILLEGAL,
    );
}

#[test]
fn declaration_requires_one_named_enum_register_and_one_driver() {
    let src = machine(VALID);
    for attr in [
        "@fsm",
        "@fsm(mode,mode)",
        "@fsm(1)",
        "@fsm(state)",
        "@fsm(mode) @fsm(mode)",
    ] {
        rejects(&src.replace("@fsm(mode)", attr), INVALID);
    }
    rejects(&src.replace("reset(rst,Phase.Idle)", ""), INVALID);
    rejects(
        "@fsm(q) cell T(clk:in Clock,rst:in Reset) {reg q:Bit reset(rst,0) next q:=q}",
        INVALID,
    );
    rejects(
        "enum E {A,B} @fsm(q) cell T(clk:in Clock,rst:in Reset) {reg q:E reset(rst,E.A)}",
        INVALID,
    );
    rejects("@fsm(absent) cell T() {}", INVALID);
}

#[test]
fn each_attribute_selects_one_register_even_when_an_enum_is_shared() {
    let graphs = graph(
        "enum E {A,B}
        @fsm(left) @fsm(right) cell T(clk:in Clock,rst:in Reset) {
            reg left:E reset(rst,E.A) reg right:E reset(rst,E.B)
            next left := match left { .A => E.B, .B => left }
            next right := match right { .A => right, .B => E.A }
        }",
    );
    assert_eq!(graphs.len(), 2);
    assert_ne!(graphs[0].register, graphs[1].register);
    assert_eq!(graphs[0].enumeration, graphs[1].enumeration);
    assert_eq!(graphs[0].owner, graphs[1].owner);
    assert_eq!(
        (graphs[0].reset.as_str(), graphs[1].reset.as_str()),
        ("A", "B")
    );
}

#[test]
fn imported_signature_stubs_are_not_treated_as_implemented_empty_cells() {
    let ast = SourceParser::new(&machine(VALID)).parse_file().unwrap();
    let stub = signature_stub_file(&ast);
    let result = SemanticSession::new(&[stub]).check();
    assert!(
        result.diagnostics().is_empty(),
        "{:?}",
        result.diagnostics()
    );
    assert!(
        result
            .tir()
            .unwrap()
            .design()
            .state_machines()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn attributes_on_other_declarations_are_rejected_instead_of_dropped() {
    for decl in [
        "extern cell T()",
        "const N:nat=2",
        "map id(x:Bit)->Bit=x",
        "bundle T{x:Bit}",
    ] {
        let src = format!("@fsm(q) {decl}");
        let err = SourceParser::new(&src).parse_file().expect_err(&src);
        assert!(
            err.iter().any(|d| d.message.contains("@fsm")),
            "{src} {err:?}"
        );
    }
}
