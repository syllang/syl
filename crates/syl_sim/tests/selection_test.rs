use syl_hw::{
    HwExpr, HwInstance, HwItem, HwOrigin, ParametricHwDesign, ParametricHwItem, ParametricHwModule,
};
use syl_sim::{SimDesign, SimError};

fn origin() -> HwOrigin {
    HwOrigin::new(Default::default(), 0, 0, vec![])
}

fn module(name: &str, path: &str, items: Vec<ParametricHwItem>) -> ParametricHwModule {
    ParametricHwModule::new(name, vec![], vec![], items)
        .with_origin(Some(origin()))
        .with_canonical_path(path.split('.').map(str::to_owned).collect())
}

fn parent(child: HwInstance) -> ParametricHwModule {
    module(
        "syl_wire",
        "pkg.wire",
        vec![ParametricHwItem::core(HwItem::Instance(child), origin())],
    )
}

fn assert_selection_error(hw: &ParametricHwDesign, query: &str) {
    let message = hw
        .select_top_including_extern(query)
        .unwrap_err()
        .to_string();
    for err in [
        SimDesign::from_hwir(hw, query, &Default::default()).unwrap_err(),
        SimDesign::from_hwir_with_bindings(hw, query, &Default::default()).unwrap_err(),
    ] {
        assert!(matches!(err, SimError::Invalid(actual) if actual == message));
    }
}

#[test]
fn exact_selectors_preserve_the_requested_root_and_physical_instance_names() {
    // A target without an optional canonical path is identified by its emitted name.
    let child = HwInstance::new("Leaf", vec![], "u_inst", vec![]).with_source_name("child");
    let hw = ParametricHwDesign::new(vec![parent(child), module("Leaf", "part.Leaf", vec![])]);
    for top in ["wire", "pkg.wire", "syl_wire"] {
        let (design, bindings) =
            SimDesign::from_hwir_with_bindings(&hw, top, &Default::default()).unwrap();
        assert_eq!(design.instances[0].source.path, top);
        assert_eq!(design.instances[1].source.path, format!("{top}.child"));
        assert_eq!(bindings.instances[0].name, "syl_wire");
        assert_eq!(bindings.instances[1].name, "u_inst");
        let family = design.instances[1].template;
        assert_eq!(design.families[family.0].module, ["part", "Leaf"]);
    }
}

#[test]
fn ambiguous_tops_are_rejected_but_explicit_external_bindings_remain_possible() {
    for reversed in [true, false] {
        let mut modules = vec![
            module("Top", "z.Top", vec![]),
            module("a__Top", "a.Top", vec![]),
            module("Vendor", "other.Vendor", vec![]).with_extern(true),
        ];
        if reversed {
            modules.reverse();
        }
        let hw = ParametricHwDesign::new(modules);
        for query in ["Top", "missing"] {
            assert_selection_error(&hw, query);
        }
        for top in ["Vendor", "other.Vendor"] {
            assert!(hw.select_top(top).is_err());
            let design = SimDesign::from_hwir(&hw, top, &Default::default()).unwrap();
            assert_eq!(design.externs.len(), 1);
            assert_eq!(
                design.instances[design.externs[0].instance.0].source.path,
                top
            );
        }
        for top in ["a.Top", "z.Top"] {
            let design = SimDesign::from_hwir(&hw, top, &Default::default()).unwrap();
            assert_eq!(design.families[0].module.join("."), top);
        }
    }
}

#[test]
fn a_stale_module_name_cannot_silently_redirect_the_selected_instance() {
    for emitted in ["Missing", "Other"] {
        let child = HwInstance::new(emitted, vec![], "u", vec![])
            .with_target_canonical_path(vec!["pkg".into(), "Leaf".into()]);
        let hw = ParametricHwDesign::new(vec![
            parent(child),
            module("Leaf", "pkg.Leaf", vec![]),
            module("Other", "pkg.Other", vec![]),
        ]);
        assert_selection_error(&hw, "pkg.wire");
    }
}

#[test]
fn legacy_modules_without_canonical_paths_have_distinct_specialization_families() {
    let bare = |name: &str, items| {
        ParametricHwModule::new(name, vec![], vec![], items).with_origin(Some(origin()))
    };
    let link = |target: &str, name: &str| {
        ParametricHwItem::core(
            HwItem::Instance(HwInstance::new(target, vec![], name, vec![])),
            origin(),
        )
    };
    let hw = ParametricHwDesign::new(vec![
        bare(
            "Top",
            vec![link("Leaf", "a"), link("Other", "b"), link("Leaf", "c")],
        ),
        bare("Leaf", vec![]),
        bare("Other", vec![]),
    ]);
    let design = SimDesign::from_hwir(&hw, "Top", &Default::default()).unwrap();
    let modules = design
        .instance_families()
        .iter()
        .map(|f| f.module.join("."))
        .collect::<Vec<_>>();
    assert_eq!(modules, ["Top", "Leaf", "Other"]);
    let ids = design
        .instances
        .iter()
        .map(|i| i.template.0)
        .collect::<Vec<_>>();
    assert_eq!(ids, [0, 1, 2, 1]);

    let recursive = ParametricHwDesign::new(vec![bare("Top", vec![link("Top", "loop")])]);
    let failure = SimDesign::from_hwir(&recursive, "Top", &Default::default()).unwrap_err();
    assert!(
        matches!(failure, SimError::Invalid(message) if message.contains("recursive instance Top.loop"))
    );
}

#[test]
fn generated_loops_reserve_inherited_scope_work_before_entering_the_body() {
    let repeat = |index: &str, n, body| ParametricHwItem::StaticFor {
        index: index.into(),
        start: HwExpr::Int(0),
        end: HwExpr::Int(n),
        label: index.into(),
        items: vec![body],
        origin: origin(),
    };
    // A self-reference gives a distinct immediate error if we enter the body.
    let body = || {
        ParametricHwItem::core(
            HwItem::Instance(HwInstance::new("Top", vec![], "again", vec![])),
            origin(),
        )
    };
    for item in [
        repeat("i", u64::MAX, body()),
        repeat("i", 1, repeat("j", u64::MAX, body())),
        repeat("i", 500_000, repeat("j", 200_000, body())),
    ] {
        let hw = ParametricHwDesign::new(vec![module("Top", "pkg.Top", vec![item])]);
        let error = SimDesign::from_hwir(&hw, "Top", &Default::default()).unwrap_err();
        assert!(matches!(error, SimError::Invalid(message) if message.contains("work budget")));
    }
}
