use super::{EirBuildStage, HardwareCompiler};
use crate::eir::{EirExpr, EirItem, EirModule, EirOrigin, EirPlace, EirRawDesign};
use syl_span::{SourceId, Span};

fn module(package: &str, items: Vec<EirItem>) -> EirBuildStage {
    let module = EirModule::new("Leaf", Vec::new(), Vec::new(), items)
        .with_canonical_path(vec![package.into(), "Leaf".into()]);
    EirBuildStage::new(EirRawDesign::new(vec![module]))
}

fn drive(rhs: EirExpr, span: Span) -> EirItem {
    EirItem::Drive {
        lhs: EirPlace::Ident("missing".into()),
        rhs,
        reads: Vec::new(),
        origin: EirOrigin::new(span, Vec::new()),
    }
}

#[test]
fn composing_cached_and_raw_modules_validates_raw_input_without_mutating_the_cache() {
    let mut cached = module("cached", Vec::new());
    cached.mark_validated();
    let span = Span::new_in(SourceId::new(4), 10, 20);
    let raw = module("raw", vec![drive(EirExpr::const_cycle("WIDTH"), span)]);
    let compiler = HardwareCompiler::new();
    let output = compiler.output_from_modules(&[&cached, &raw], &|| false);
    let build = output.eir_build().unwrap();
    assert_eq!(build.module_count(), 2);
    assert_eq!(build.design.modules()[0].name(), "cached__Leaf");
    assert_eq!(build.design.modules()[1].name(), "raw__Leaf");
    assert!(output.eir_validation().is_none());
    assert!(output.eir_facts().is_none());
    assert!(output.hwir().is_none());
    assert_eq!(output.diagnostics().len(), 1);
    assert_eq!(output.diagnostics()[0].span, span);
    assert_eq!(
        output.diagnostics()[0].code.as_deref(),
        Some("E_MIDDLE_CONST_CYCLE")
    );

    let reused = compiler.output_from_modules(&[&cached], &|| false);
    assert_eq!(reused.hwir().unwrap().modules()[0].name(), "Leaf");
    assert_eq!(raw.design.modules()[0].name(), "Leaf");
    assert!(!raw.is_validated());
}

#[test]
fn driver_fact_errors_keep_composed_eir_and_all_failure_spans() {
    let spans = [Span::new(10, 20), Span::new(30, 40)];
    let raw = module("raw", spans.map(|span| drive(EirExpr::Int(0), span)).into());
    let output = HardwareCompiler::new().output_from_modules(&[&raw], &|| false);
    assert_eq!(output.eir_validation().unwrap().module_count(), 1);
    assert_eq!(output.eir().unwrap().drive_count(), 2);
    assert!(output.driver_facts().is_none());
    assert!(output.drc().is_none());
    assert!(output.metadata().is_none());
    assert!(output.hwir().is_none());
    assert_eq!(output.diagnostics().len(), spans.len());
    for (diagnostic, span) in output.diagnostics().iter().zip(spans) {
        assert_eq!(diagnostic.span, span);
        assert_eq!(
            diagnostic.code.as_deref(),
            Some("E_MIDDLE_UNKNOWN_HW_OBJECT")
        );
    }
}
