//! The direct compiler and incremental module queries have different inputs,
//! but they must agree on the design and on every completed stage.

#[path = "pipeline_contract_test/erased_callback_test.rs"]
mod erased_callback_test;

use std::cell::Cell;

use syl_elab::{EirBuildStage, ElaborationOutput, HardwareCompiler};
use syl_sema::{SemanticSession, TirAnalysis};
use syl_span::{Diagnostic, SourceId, Span};
use syl_syntax::SourceParser;

const VALID: &str = r#"
cell Child(x: in Bit, y: out Bit) {
    y := x
}

cell Top(x: in Bit, y: out Bit) {
    signal tmp: Bit
    let child = place Child(x: x, y: tmp)
    y := tmp
}
"#;

fn analyze(source: &str) -> TirAnalysis {
    let ast = SourceParser::new_in(source, SourceId::new(17))
        .parse_file()
        .unwrap();
    SemanticSession::new(&[ast])
        .resolve_hir()
        .unwrap()
        .check_tir()
        .unwrap()
}

fn build_modules(tir: &TirAnalysis, names: &[&str]) -> Vec<EirBuildStage> {
    let compiler = HardwareCompiler::new();
    let const_mir = compiler.const_mir_stage(tir).unwrap();
    let map_ir = compiler.map_ir_stage(tir).unwrap();
    names
        .iter()
        .map(|name| {
            let path = ["file0".to_owned(), (*name).to_owned()];
            let module = compiler
                .module_eir_stage(tir, &const_mir, &map_ir, &path)
                .unwrap();
            assert_eq!(module.module_count(), 1);
            module
        })
        .collect()
}

fn cancel_after(checkpoints: usize) -> impl Fn() -> bool {
    let calls = Cell::new(0);
    move || {
        let previous = calls.get();
        calls.set(previous + 1);
        previous >= checkpoints
    }
}

#[test]
fn string_declarations_retain_their_kind_through_hardware_lowering() {
    use syl_elab::specialization::{Bindings, ParamValue, bindings, instance_parameters};
    use syl_hw::{HwInstance, HwParamBind};
    for ty in ["string", "Str"] {
        let source = format!(
            r#"cell Top<IMAGE:{ty}, FILE:{ty}="firmware.hex", MIRROR:{ty}=FILE,>(i:in Bit,o:out Bit) {{o:=i}}"#
        );
        let design = HardwareCompiler::new()
            .compile_tir(&analyze(&source))
            .unwrap();
        let selection = design.select_top("Top").unwrap();
        let top = selection.top();
        assert_eq!(top.params().len(), 3);
        for p in top.params() {
            assert!(p.is_string(), "{}", p.name());
            assert!(!p.is_bool());
            let child = HwInstance::new("Top", vec![HwParamBind::new(p.name(), "1")], "t", vec![]);
            assert!(instance_parameters(top, &child, &Bindings::new(), "Parent.t").is_err());
        }
        for value in [ParamValue::Nat(1), ParamValue::Bool(true)] {
            let values = Bindings::from([("IMAGE".into(), value)]);
            assert_eq!(
                bindings(top, &values).unwrap_err(),
                "wrong parameter type for Top.IMAGE"
            );
        }
    }
}

const STAGES: [&str; 10] = [
    "const_mir",
    "map_ir",
    "eir_build",
    "eir_validation",
    "eir_facts",
    "eir",
    "driver_facts",
    "drc",
    "metadata",
    "hwir",
];

fn completed(output: &ElaborationOutput) -> Vec<&'static str> {
    let present = [
        output.const_mir().is_some(),
        output.map_ir().is_some(),
        output.eir_build().is_some(),
        output.eir_validation().is_some(),
        output.eir_facts().is_some(),
        output.eir().is_some(),
        output.driver_facts().is_some(),
        output.drc().is_some(),
        output.metadata().is_some(),
        output.hwir().is_some(),
    ];
    STAGES
        .into_iter()
        .zip(present)
        .filter_map(|(stage, present)| present.then_some(stage))
        .collect()
}

#[test]
fn cancellation_exposes_exactly_the_completed_stages() {
    let tir = analyze(VALID);
    let compiler = HardwareCompiler::new();
    for allowed in 0..=STAGES.len() {
        let output = compiler.output_for_tir_with_token(&tir, &cancel_after(allowed));
        assert_eq!(completed(&output), STAGES[..allowed]);
        assert!(output.diagnostics().is_empty());

        // Strict compilation skips the optional metadata pass.
        let strict = compiler
            .compile_tir_with_token(&tir, &cancel_after(allowed))
            .unwrap();
        assert_eq!(strict.is_some(), allowed >= STAGES.len() - 1);
    }
}

#[test]
fn module_cancellation_keeps_validation_and_composition_boundaries() {
    let tir = analyze(VALID);
    let modules = build_modules(&tir, &["Child", "Top"]);
    let stages = modules.iter().collect::<Vec<_>>();
    let compiler = HardwareCompiler::new();
    // Modules already own Const MIR and Map IR. Raw assembly + validation
    // and fact collection + composition are each one cancellation interval.
    for (allowed, end) in [2, 4, 6, 7, 8, 9, 10].into_iter().enumerate() {
        let output = compiler.output_from_modules(&stages, &cancel_after(allowed));
        assert_eq!(completed(&output), STAGES[2..end]);
        assert!(output.diagnostics().is_empty());
    }
}

#[test]
fn strict_inspected_and_composed_designs_agree_for_the_same_summaries() {
    let tir = analyze(VALID);
    let compiler = HardwareCompiler::new();
    let inspected = compiler.output_for_tir(&tir);
    let strict = compiler.compile_tir(&tir).unwrap();
    let modules = build_modules(&tir, &["Child", "Top"]);
    let stages = modules.iter().collect::<Vec<_>>();
    let composed = HardwareCompiler::with_opaque_summaries(tir.opaque_summaries().clone())
        .output_from_modules(&stages, &|| false);

    assert_eq!(completed(&inspected), STAGES);
    assert_eq!(completed(&composed), STAGES[2..]);
    assert!(inspected.diagnostics().is_empty());
    assert!(composed.diagnostics().is_empty());
    assert_eq!(inspected.metadata(), composed.metadata());
    assert_eq!(
        inspected.eir().unwrap().debug_dump(),
        composed.eir().unwrap().debug_dump()
    );
    // ParametricHwDesign has no PartialEq. Compare its full structure,
    // including item origins, instead of the module names in debug_dump().
    for output in [&inspected, &composed] {
        assert_eq!(
            format!("{:?}", output.hwir().unwrap()),
            format!("{strict:?}")
        );
    }
}

#[test]
fn drc_failure_retains_all_ordered_diagnostics_and_strict_first_error() {
    let tir = analyze(
        r#"
cell Bad(y: out Bit, z: out Bit) {
    y := 0
    y := 1
    z := 0
    z := 1
}
"#,
    );
    let compiler = HardwareCompiler::new();
    let inspected = compiler.output_for_tir(&tir);
    let [module] = build_modules(&tir, &["Bad"]).try_into().unwrap();
    let composed = compiler.output_from_modules(&[&module], &|| false);

    assert_eq!(completed(&inspected), STAGES[..7]);
    assert_eq!(completed(&composed), STAGES[2..7]);
    let diagnostics = inspected.diagnostics();
    assert_eq!(diagnostics.len(), 2);
    for diagnostic in diagnostics {
        assert_eq!(
            diagnostic.code.as_deref(),
            Some("E_MIDDLE_DUPLICATE_HARDWARE_DRIVER")
        );
        assert_eq!(diagnostic.span.source, SourceId::new(17));
        assert!(!diagnostic.related.is_empty());
    }
    assert!(diagnostics[0].span.start < diagnostics[1].span.start);
    assert_eq!(composed.diagnostics(), diagnostics);
    assert_eq!(compiler.diagnostics(&tir), diagnostics);
    assert_eq!(
        compiler.compile_tir(&tir).unwrap_err().diagnostic(),
        &diagnostics[0]
    );

    // Cancellation just before DRC must not report later errors.
    assert!(
        compiler
            .diagnostics_with_token(&tir, &cancel_after(7))
            .is_empty()
    );
    assert!(
        compiler
            .compile_tir_with_token(&tir, &cancel_after(7))
            .unwrap()
            .is_none()
    );
}

#[test]
fn module_query_failure_reports_diagnostics_without_inventing_stages() {
    let diagnostic = Diagnostic::new(Span::default(), "failed to build module");
    let output = HardwareCompiler::new().diagnostics_output(vec![diagnostic.clone()]);
    assert!(completed(&output).is_empty());
    assert_eq!(output.diagnostics(), &[diagnostic]);
}

#[test]
fn missing_child_module_stops_after_validation_and_before_facts() {
    let tir = analyze(VALID);
    let modules = build_modules(&tir, &["Top"]);
    let output = HardwareCompiler::new().output_from_modules(&[&modules[0]], &|| false);
    assert_eq!(completed(&output), STAGES[2..4]);
    let [diagnostic] = output.diagnostics() else {
        panic!(
            "expected one missing child error, got {:?}",
            output.diagnostics()
        );
    };
    assert_eq!(
        diagnostic.code.as_deref(),
        Some("E_MIDDLE_UNKNOWN_HW_OBJECT")
    );
    assert_eq!(diagnostic.span.source, SourceId::new(17));
}

#[test]
fn cached_modules_pick_up_new_overlays_without_changing_older_metadata() {
    use syl_sema::{OpaqueItemKind, OpaqueItemSummary, TrustBoundary};

    let tir = analyze(VALID);
    let modules = build_modules(&tir, &["Child", "Top"]);
    let stages = modules.iter().collect::<Vec<_>>();
    let mut compiler = HardwareCompiler::with_opaque_summaries(tir.opaque_summaries().clone());
    let before = compiler.output_from_modules(&stages, &|| false);
    let overlay = OpaqueItemSummary::builder(OpaqueItemKind::PrecompiledCell, "Child")
        .trust_boundary(TrustBoundary::VendorBlackBox {
            vendor: "acme".into(),
        })
        .build();
    compiler.register_opaque_summary(overlay.clone());
    let after = compiler.output_from_modules(&stages, &|| false);
    let direct = HardwareCompiler::with_opaque_summaries([overlay].into_iter().collect())
        .output_for_tir(&tir);

    assert_eq!(before.opaque_summaries(), Some(tir.opaque_summaries()));
    assert_eq!(after.opaque_summaries(), Some(compiler.opaque_summaries()));
    assert_ne!(before.opaque_summaries(), after.opaque_summaries());
    assert_eq!(after.metadata(), direct.metadata());
    assert!(after.hwir().is_some());
    assert!(direct.hwir().is_some());
}

#[test]
fn generated_loop_index_never_reads_a_signal_from_the_other_branch() {
    let signal = "signal idx_0: Bit := i";
    let instances = "let cs = for idx in 0..N { place Consumer(x: bus[idx]) }";
    for (then_body, else_body) in [(signal, instances), (instances, signal)] {
        let tir = analyze(&format!(
            "extern cell Consumer(x: in Bit)\ncell T<A: bool, N: nat>(bus: in UInt<N>, i: in Bit) {{
                if A {{ {then_body} }} else {{ {else_body} }}
            }}\n"
        ));
        let compiler = HardwareCompiler::new();
        let modules = build_modules(&tir, &["Consumer", "T"]);
        let stages = modules.iter().collect::<Vec<_>>();
        for output in [
            compiler.output_for_tir(&tir),
            compiler.output_from_modules(&stages, &|| false),
        ] {
            let facts = output.eir_facts().unwrap();
            assert!(facts.contains_created_object("T", "idx_0"));
            assert!(facts.contains_read("T", "i"));
            assert!(!facts.contains_read("T", "idx_0"), "{}", facts.debug_dump());
            assert!(facts.contains_read("T", "idx(bus,idx_0)"));
            assert_eq!(facts.read_count(), 2);
            assert_eq!(output.driver_facts().unwrap().read_count(), 2);
            assert!(
                output.diagnostics().is_empty(),
                "{:?}",
                output.diagnostics()
            );
            assert!(output.hwir().is_some());
        }
    }
}
