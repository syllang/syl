use super::*;
use syl_span::SourceId;

fn origin() -> HwOrigin {
    HwOrigin::new(SourceId::UNKNOWN, 0, 0, vec![])
}

fn memory(file: Option<&str>) -> HwItem {
    HwItem::MemoryDecl {
        init: vec![],
        init_file: file.map(str::to_owned),
        name: "words".into(),
        elem_width: "8".into(),
        depth: "4".into(),
    }
}

#[test]
fn memory_images_include_each_generated_declaration_in_module_order() {
    let nested = HwItem::StaticIf {
        cond: HwExpr::Bool(false),
        label: "choose".into(),
        then_items: vec![memory(Some("a.hex"))],
        else_items: vec![HwItem::StaticFor {
            index: "j".into(),
            start: HwExpr::Int(0),
            end: HwExpr::Int(4),
            label: "inner".into(),
            items: vec![memory(None), memory(Some("b.hex"))],
        }],
    };
    let core = |item| ParametricHwItem::core(item, origin());
    let outer = ParametricHwItem::StaticFor {
        index: "i".into(),
        start: HwExpr::Int(0),
        end: HwExpr::Int(8),
        label: "outer".into(),
        items: vec![ParametricHwItem::StaticIf {
            cond: HwExpr::Bool(true),
            label: "select".into(),
            then_items: vec![core(nested)],
            else_items: vec![core(memory(Some("c.hex")))],
            origin: origin(),
        }],
        origin: origin(),
    };
    let design = ParametricHwDesign::new(vec![
        ParametricHwModule::new(
            "Generated",
            vec![],
            vec![],
            vec![outer, core(memory(Some("d.hex")))],
        ),
        ParametricHwModule::new("Shared", vec![], vec![], vec![core(memory(Some("a.hex")))]),
    ]);
    assert_eq!(
        design.memory_init_files().collect::<Vec<_>>(),
        ["a.hex", "b.hex", "c.hex", "d.hex", "a.hex"]
    );
}
