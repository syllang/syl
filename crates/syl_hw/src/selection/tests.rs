use super::*;
use crate::{HwExpr, HwOrigin, ParametricHwItem};

fn module(path: &str, name: &str, items: Vec<ParametricHwItem>) -> ParametricHwModule {
    ParametricHwModule::new(name, vec![], vec![], items)
        .with_canonical_path(path.split('.').map(str::to_owned).collect())
}

fn origin() -> HwOrigin {
    HwOrigin::new(Default::default(), 0, 0, vec![])
}

fn child(name: &str) -> ParametricHwItem {
    ParametricHwItem::core(instance(name), origin())
}

fn instance(name: &str) -> HwItem {
    HwItem::Instance(HwInstance::new(name, vec![], "u", vec![]))
}

#[test]
fn canonical_paths_and_unique_short_names_select_exact_modules() {
    let design = ParametricHwDesign::new(vec![
        module("z.Send", "z__Send", vec![]),
        module("a.Send", "a__Send", vec![]),
        module("z.wire", "syl_wire", vec![child("z__Send")]),
        module("a.Other", "Other", vec![]).with_extern(true),
    ]);
    for query in ["z.Send", "z__Send"] {
        let chosen = design.select_top(query).unwrap();
        assert_eq!(chosen.top().name(), "z__Send");
        assert_eq!(chosen.modules().len(), 1);
    }
    assert_eq!(design.select_top("wire").unwrap().top().name(), "syl_wire");
    let err = design.select_top("Send").unwrap_err();
    assert!(matches!(&err, HwSelectionError::AmbiguousTop { paths, .. }
        if *paths == ["a.Send", "z.Send"]));
    assert!(err.to_string().contains("a.Send, z.Send"));
    for query in ["Missing", "send", "", ".Send", "a..Send", "a.Send."] {
        assert!(matches!(
            design.select_top(query),
            Err(HwSelectionError::UnknownTop { .. })
        ));
    }
    assert!(matches!(
        design.select_top("Other"),
        Err(HwSelectionError::ExternTop { .. })
    ));
    let modeled = design.select_top_including_extern("a.Other").unwrap();
    assert!(modeled.top().is_extern());
    assert_eq!(modeled.modules().len(), 1);
    assert_eq!(design.select_top_including_extern("Send").unwrap_err(), err);
    assert_eq!(
        design
            .root_modules()
            .unwrap()
            .iter()
            .map(|m| m.name())
            .collect::<Vec<_>>(),
        ["a__Send", "syl_wire"]
    );
}

#[test]
fn dependencies_include_nested_conditional_and_loop_targets_once_in_stable_order() {
    for reversed in [false, true] {
        let mut modules = vec![
            module(
                "a.Top",
                "Top",
                vec![
                    ParametricHwItem::StaticFor {
                        index: "i".into(),
                        start: HwExpr::Int(0),
                        end: HwExpr::Int(2),
                        label: "items".into(),
                        origin: origin(),
                        items: vec![ParametricHwItem::StaticIf {
                            cond: HwExpr::Bool(true),
                            label: "choice".into(),
                            origin: origin(),
                            then_items: vec![child("B")],
                            else_items: vec![child("A")],
                        }],
                    },
                    child("Vendor"),
                ],
            ),
            module("a.B", "B", vec![child("Shared")]),
            module("a.A", "A", vec![child("Shared")]),
            module("a.Shared", "Shared", vec![child("Vendor")]),
            module("a.Vendor", "Vendor", vec![]).with_extern(true),
            module("a.Disconnected", "Disconnected", vec![]),
        ];
        if reversed {
            modules.reverse();
        }
        let design = ParametricHwDesign::new(modules);
        let selected = design.select_top("Top").unwrap();
        let names = selected
            .modules()
            .iter()
            .map(|m| m.name())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Vendor", "Shared", "A", "B", "Top"]);
        let vendor = HwInstance::new("Vendor", vec![], "u", vec![])
            .with_target_canonical_path(vec!["a".into(), "Vendor".into()]);
        assert!(selected.target(&vendor).unwrap().is_extern());
        let disconnected = HwInstance::new("Disconnected", vec![], "u", vec![]);
        assert!(matches!(
            selected.target(&disconnected),
            Err(HwSelectionError::UnknownTarget { .. })
        ));
    }
}

#[test]
fn nested_core_items_and_unqualified_handbuilt_modules_are_supported() {
    let top = ParametricHwModule::new(
        "Top",
        vec![],
        vec![],
        vec![ParametricHwItem::core(
            HwItem::StaticIf {
                cond: HwExpr::Bool(false),
                label: "choice".into(),
                then_items: vec![instance("A")],
                else_items: vec![HwItem::StaticFor {
                    index: "i".into(),
                    start: HwExpr::Int(0),
                    end: HwExpr::Int(2),
                    label: "items".into(),
                    items: vec![instance("B")],
                }],
            },
            origin(),
        )],
    );
    let design = ParametricHwDesign::new(vec![
        top,
        ParametricHwModule::new("A", vec![], vec![], vec![]),
        ParametricHwModule::new("B", vec![], vec![], vec![]),
    ]);
    assert_eq!(design.select_top("Top").unwrap().modules().len(), 3);
    assert_eq!(design.root_modules().unwrap().len(), 1);
}

#[test]
fn malformed_modules_fail_closed() {
    for (path, name) in [("b.One", "One"), ("a.One", "Two")] {
        let design = ParametricHwDesign::new(vec![
            module("a.One", "One", vec![]),
            module(path, name, vec![]),
        ]);
        assert!(matches!(
            design.select_top("One"),
            Err(HwSelectionError::DuplicateModule { .. })
        ));
        assert!(design.root_modules().is_err());
    }
    let wrong = HwInstance::new("One", vec![], "u", vec![])
        .with_target_canonical_path(vec!["b".into(), "One".into()]);
    let design = ParametricHwDesign::new(vec![
        module(
            "a.Top",
            "Top",
            vec![ParametricHwItem::core(HwItem::Instance(wrong), origin())],
        ),
        module("a.One", "One", vec![]),
        module("a.Missing", "Missing", vec![child("Absent")]),
    ]);
    assert!(matches!(
        design.select_top("Top"),
        Err(HwSelectionError::MismatchedTarget { .. })
    ));
    assert!(matches!(
        design.select_top("Missing"),
        Err(HwSelectionError::UnknownTarget { .. })
    ));
    assert_eq!(design.select_top("One").unwrap().modules().len(), 1);
}

#[test]
fn recursive_generated_implementations_are_linked_only_once() {
    let design = ParametricHwDesign::new(vec![
        module(
            "a.Delay",
            "Delay",
            vec![ParametricHwItem::StaticIf {
                cond: HwExpr::Ident("MORE".into()),
                label: "stage".into(),
                origin: origin(),
                then_items: vec![child("Delay"), child("Register")],
                else_items: vec![],
            }],
        ),
        module("a.Register", "Register", vec![]),
    ]);
    let selected = design.select_top("Delay").unwrap();
    assert_eq!(
        selected
            .modules()
            .iter()
            .map(|m| m.name())
            .collect::<Vec<_>>(),
        ["Register", "Delay"]
    );
    assert_eq!(design.root_modules().unwrap()[0].name(), "Delay");
}

#[test]
fn selected_images_cover_both_generate_arms_and_nested_dependencies_once() {
    let image = |path: &str| {
        ParametricHwItem::core(
            HwItem::MemoryDecl {
                name: "words".into(),
                init: vec![],
                init_file: Some(path.into()),
                elem_width: "8".into(),
                depth: "4".into(),
            },
            origin(),
        )
    };
    let design = ParametricHwDesign::new(vec![
        module("a.Unused", "Unused", vec![image("other.hex")]),
        module("a.Leaf", "Leaf", vec![image("shared.hex")]),
        module(
            "a.Top",
            "Top",
            vec![
                child("Leaf"),
                ParametricHwItem::StaticIf {
                    cond: HwExpr::Ident("ENABLED".into()),
                    label: "choice".into(),
                    origin: origin(),
                    then_items: vec![image("shared.hex")],
                    else_items: vec![ParametricHwItem::StaticFor {
                        index: "i".into(),
                        start: HwExpr::Int(0),
                        end: HwExpr::Int(2),
                        label: "replicas".into(),
                        origin: origin(),
                        items: vec![image("backup.hex")],
                    }],
                },
            ],
        ),
    ]);
    let top = design.select_top("Top").unwrap();
    assert_eq!(top.memory_init_files(), ["backup.hex", "shared.hex"]);
    assert_eq!(top.memory_init_origin("backup.hex"), Some(&origin()));
    assert_eq!(top.memory_init_origin("other.hex"), None);
    assert_eq!(
        design.select_top("Leaf").unwrap().memory_init_files(),
        ["shared.hex"]
    );
}
