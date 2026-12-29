use syl_hir::{DefId, HirDesign, HirInterfaceItem};
use syl_span::{SourceId, Span};
use syl_syntax::{Item, SourceParser};

#[test]
fn view_identifiers_keep_their_token_spans_across_lowering_and_relocation() {
    let source = "interface Link { valid:Bit view // 方向\n tap { in // 信号\n valid } }";
    let id = SourceId::new(3);
    let file = SourceParser::new_in(source, id).parse_file().unwrap();
    let [Item::Interface(interface)] = file.items.as_slice() else {
        panic!("expected a single interface");
    };
    let mut design = HirDesign::empty();
    let def = DefId::new(0);
    design
        .interfaces_mut()
        .insert(def, HirInterfaceItem::from(interface));
    let view = &design.interfaces()[&def].views[0];
    let expected = |name: &str| {
        let start = source.rfind(name).unwrap();
        Span::new_in(id, start, start + name.len())
    };
    assert_eq!(view.name_span, expected("tap"));
    assert_eq!(view.fields[0].name_span, expected("valid"));
    assert_eq!(
        &source[view.span.start..view.span.end],
        "view // 方向\n tap { in // 信号\n valid }"
    );

    let shift = |span: Span| Span::new_in(SourceId::new(5), span.start + 20, span.end + 20);
    let relocated = design.relocated(&shift);
    let moved = &relocated.interfaces()[&def].views[0];
    assert_eq!(moved.name_span, shift(view.name_span));
    assert_eq!(moved.fields[0].name_span, shift(view.fields[0].name_span));
}
