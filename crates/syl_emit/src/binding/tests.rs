use crate::{EmitOptions, SystemVerilogBackend};
use syl_hw::{
    HwDirection, HwExpr, HwInstance, HwItem, HwOrigin, HwParam, HwParamBind, HwPort,
    ParamValue::{self, Bool, Nat},
    ParametricHwDesign, ParametricHwItem, ParametricHwModule,
};

fn top(params: Vec<HwParam>) -> ParametricHwDesign {
    ParametricHwDesign::new(vec![ParametricHwModule::new(
        "Top",
        params,
        vec![HwPort::new(HwDirection::In, "W", "input")],
        vec![],
    )])
}

fn bound(parameters: &[(&str, ParamValue)]) -> SystemVerilogBackend {
    SystemVerilogBackend::new().with_top_parameters(
        parameters
            .iter()
            .map(|&(name, value)| (name.to_string(), value))
            .collect(),
    )
}

#[test]
fn root_parameters_are_local_in_every_layout_while_templates_remain_open() {
    let design = top(vec![
        HwParam::new("W", "1"),
        HwParam::new("parameter", "true").with_bool(true),
        HwParam::new("LARGE", "0"),
    ]);
    let backend = bound(&[
        ("W", Nat(8)),
        ("parameter", Bool(false)),
        ("LARGE", Nat(u64::MAX)),
    ]);
    let options = EmitOptions::new();
    let source = backend
        .emit_top_with_options(&design, "Top", &options, None)
        .unwrap();
    let split = backend
        .emit_top_files_with_options(&design, "Top", &options, None)
        .unwrap();
    let combined = backend
        .emit_mapped_with_options(&design, Some("Top"), &options, None)
        .unwrap();
    assert_eq!(source, split.files()[0].content());
    assert_eq!(source, combined.content());
    assert_eq!(split.files()[0].module_map(), &combined.modules()[0]);
    assert!(source.contains("localparam W = 8"));
    assert!(source.contains(r"localparam \parameter  = 1'b0"));
    assert!(source.contains("localparam LARGE = 65'sd18446744073709551615"));
    assert!(source.contains(r"(* syl$bound$parameter = \parameter  *)"));
    for symbol in combined.modules()[0].symbols() {
        assert_eq!(
            &source[symbol.start_byte()..symbol.end_byte()],
            symbol.name()
        );
    }
    let template = SystemVerilogBackend::new().emit(&design).unwrap();
    assert!(template.contains("parameter W = 1"));
    assert!(!template.contains("syl$bound$"));
    assert!(!template.contains("localparam"));
}

#[test]
fn rejects_unknown_missing_or_incompatible_bindings_before_printing() {
    let design = top(vec![HwParam::new("W", "1")]);
    let options = EmitOptions::new();
    for (params, reason) in [
        (&[][..], "missing parameter Top.W"),
        (&[("W", Bool(true))][..], "wrong type for parameter Top.W"),
        (
            &[("W", Nat(2)), ("EXTRA", Nat(8))][..],
            "unknown parameter Top.EXTRA",
        ),
    ] {
        let err = bound(params)
            .emit_top_with_options(&design, "Top", &options, None)
            .unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
    let backend = bound(&[("W", Nat(2))]);
    assert!(
        backend
            .emit(&design)
            .unwrap_err()
            .to_string()
            .contains("selected top")
    );
    for string in [
        HwParam::new("W", r#""""#),
        HwParam::new("W", "FILE")
            .with_string()
            .with_default_expr(Some(HwExpr::Ident("FILE".into()))),
    ] {
        let text = top(vec![string]);
        assert!(
            backend
                .emit_top_with_options(&text, "Top", &options, None)
                .unwrap_err()
                .to_string()
                .contains("wrong type for parameter Top.W")
        );
    }
}

#[test]
fn recursive_instances_use_a_private_template_and_keep_original_origins() {
    let origin = HwOrigin::new(Default::default(), 1, 5, vec![]);
    let call = ParametricHwItem::core(
        HwItem::Instance(HwInstance::new(
            "Tree",
            vec![HwParamBind::new("N", "0")],
            "recur",
            vec![],
        )),
        origin.clone(),
    );
    let tree = ParametricHwModule::new(
        "Tree",
        vec![HwParam::new("N", "0")],
        vec![],
        vec![ParametricHwItem::StaticIf {
            label: "leaf".into(),
            cond: HwExpr::Ident("N".into()),
            then_items: vec![call],
            else_items: vec![],
            origin: origin.clone(),
        }],
    )
    .with_canonical_path(vec!["demo".into(), "Tree".into()])
    .with_origin(Some(origin.clone()));
    let taken = ParametricHwModule::new("Tree__syl_template", vec![], vec![], vec![]);
    let hw = ParametricHwDesign::new(vec![tree, taken]);
    let backend = bound(&[("N", Nat(1))]);
    let output = backend
        .emit_top_files_with_options(&hw, "demo.Tree", &EmitOptions::new(), None)
        .unwrap();
    assert_eq!(
        output.filelist_lines(),
        ["Tree__syl_template_.sv", "Tree.sv"]
    );
    assert!(output.files()[0].content().contains("parameter N = 0"));
    assert!(output.files()[1].content().contains("localparam N = 1"));
    for file in output.files() {
        assert_eq!(file.canonical_path(), ["demo", "Tree"]);
        assert_eq!(file.symbols()[0].origin(), Some(&origin));
        let child = file
            .symbols()
            .iter()
            .find(|s| s.kind() == "instance")
            .unwrap();
        assert_eq!(child.origin(), Some(&origin));
        assert_eq!(child.target(), Some("Tree__syl_template_"));
        assert_eq!(child.target_canonical_path(), ["demo", "Tree"]);
    }
}
