use super::*;
use syl_hw::{
    HwConnection, HwDirection, HwExpansion, HwExpr, HwInstance, HwParam, HwPort, HwPortDomain,
};

fn origin(offset: usize) -> HwOrigin {
    HwOrigin::new(Default::default(), offset, offset + 1, vec![])
}

fn instance(target: &str, offset: usize) -> ParametricHwItem {
    // Two temporary wire declarations are inserted before an instance whose
    // identifier has already been recorded when these arguments are rendered.
    let slice = |value, width| HwExpr::Call {
        name: "$part_select".into(),
        args: vec![value, HwExpr::Int(0), HwExpr::Int(width)],
    };
    let actual = slice(slice(HwExpr::Ident("bus_data".into()), 4), 2);
    ParametricHwItem::core(
        HwItem::Instance(
            HwInstance::new(
                target,
                vec![],
                "child_inst",
                vec![HwConnection::new("bits", actual)],
            )
            .with_source_name("child")
            .with_target_canonical_path(vec!["demo".into(), target.into()]),
        ),
        origin(offset),
    )
}

fn design() -> ParametricHwDesign {
    let port = HwPort::new(HwDirection::In, "W", "bus_data")
        .with_source("bus.data", origin(2), HwPortDomain::Data)
        .with_doc(Some("data bus 💻".into()));
    let field = HwOrigin::new(
        Default::default(),
        4,
        8,
        vec![
            HwExpansion::new("Buffer", "expanded", Default::default(), 10, 19)
                .with_source_name(Some("buffer".into())),
        ],
    )
    .with_source_field(Some("temp".into()));
    let top = ParametricHwModule::new(
        "Top",
        vec![HwParam::new("W", "8")],
        vec![port],
        vec![
            ParametricHwItem::StaticIf {
                cond: HwExpr::Bool(true),
                label: "choice".into(),
                origin: origin(3),
                then_items: vec![instance("Local", 5)],
                else_items: vec![ParametricHwItem::StaticFor {
                    index: "i".into(),
                    start: HwExpr::Int(0),
                    end: HwExpr::Int(2),
                    label: "lane".into(),
                    origin: origin(6),
                    items: vec![instance("Vendor", 7)],
                }],
            },
            ParametricHwItem::core(
                HwItem::StorageDecl {
                    width: "4".into(),
                    name: "expanded_temp".into(),
                },
                field,
            ),
            ParametricHwItem::core(
                HwItem::MemoryDecl {
                    init: vec![2, 4],
                    init_file: None,
                    name: "mem".into(),
                    elem_width: "8".into(),
                    depth: "W".into(),
                },
                origin(9).with_sv_attrs(vec![("ram_style".into(), Some("block".into()))]),
            ),
        ],
    )
    .with_canonical_path(vec!["demo".into(), "Top".into()])
    .with_doc(Some("module Top\n// register expanded_temp".into()))
    .with_origin(Some(origin(1)));
    let child = |name: &str| {
        ParametricHwModule::new(
            name,
            vec![],
            vec![HwPort::new(HwDirection::In, "2", "bits")],
            vec![],
        )
        .with_canonical_path(vec!["demo".into(), name.into()])
    };
    ParametricHwDesign::new(vec![
        top,
        child("Unused"),
        child("Vendor").with_extern(true),
        child("Local"),
    ])
}

fn check_map(map: &SvModuleMap, text: &str) {
    let symbols = map.symbols();
    for symbol in symbols {
        assert_eq!(&text[symbol.start_byte()..symbol.end_byte()], symbol.name());
    }
    assert!(
        symbols
            .windows(2)
            .all(|s| s[0].end_byte() <= s[1].start_byte())
    );
    assert_eq!(symbols[0].name(), map.module_name());
    if map.module_name() != "Top" {
        return;
    }
    assert_eq!(map.canonical_path(), ["demo", "Top"]);
    assert_eq!(symbols[0].origin(), Some(&origin(1)));
    let symbol = |kind| symbols.iter().find(|s| s.kind() == kind).unwrap();
    let port = symbol("port");
    assert_eq!(port.name(), "bus_data");
    assert_eq!(port.source_name(), Some("bus.data"));
    assert_eq!(port.origin(), Some(&origin(2)));
    assert_eq!(port.direction(), Some("input"));
    assert_eq!(port.width(), Some("W"));
    let register = symbol("register");
    assert_eq!(register.source_name(), Some("temp"));
    assert_eq!(
        register.origin().unwrap().expansion_stack()[0].source_name(),
        Some("buffer")
    );
    assert!(text[..register.start_byte()].ends_with("reg [3:0] "));
    assert!(text.contains("(* ram_style = \"block\" *)"));
    assert!(text.contains("mem[0] = 2;"));
    assert_eq!(symbol("memory").width(), Some("8"));
    assert_eq!(symbol("memory").depth(), Some("W"));
    assert_eq!(symbol("genvar").origin(), Some(&origin(6)));
    let instances = symbols
        .iter()
        .filter(|s| s.kind() == "instance")
        .collect::<Vec<_>>();
    assert_eq!(instances.len(), 2);
    for instance in &instances {
        let wires = symbols
            .iter()
            .filter(|s| s.scope() == instance.scope() && s.kind() == "temporary")
            .collect::<Vec<_>>();
        assert_eq!(wires.len(), 2);
        for wire in wires {
            assert!(wire.name().starts_with("syl$part"));
            assert!(wire.end_byte() < instance.start_byte());
            assert!(wire.origin().is_none());
            assert!(wire.width().is_some());
        }
    }
    assert_eq!(instances[0].name(), instances[1].name());
    assert_eq!(instances[0].scope(), ["choice"]);
    assert_eq!(instances[0].source_name(), Some("child"));
    assert_eq!(instances[0].target(), Some("Local"));
    assert_eq!(instances[0].origin(), Some(&origin(5)));
    assert!(!instances[0].is_external_target());
    assert_eq!(instances[1].scope(), ["choice_else", "lane"]);
    assert_eq!(
        instances[1].scope()[0],
        crate::generate_else_label("choice")
    );
    assert_eq!(instances[1].origin(), Some(&origin(7)));
    assert_eq!(instances[1].target_canonical_path(), ["demo", "Vendor"]);
    assert!(instances[1].is_external_target());
}

#[test]
fn source_offsets_follow_printer_reordering_scopes_and_comments() {
    let design = design();
    let backend = SystemVerilogBackend::new();
    for enabled in [false, true] {
        let options = EmitOptions::new()
            .with_header_comment(enabled)
            .with_source_comments(enabled);
        let all = backend
            .emit_mapped_with_options(&design, None, &options, None)
            .unwrap();
        assert_eq!(
            all.content(),
            backend.emit_with_options(&design, &options, None).unwrap()
        );
        assert_eq!(all.modules().len(), 3);
        for module in all.modules() {
            check_map(module, all.content());
        }
        let selected = backend
            .emit_mapped_with_options(&design, Some("Top"), &options, None)
            .unwrap();
        assert_eq!(
            selected.content(),
            backend
                .emit_top_with_options(&design, "Top", &options, None)
                .unwrap()
        );
        assert_eq!(selected.modules().len(), 2);
        for module in selected.modules() {
            check_map(module, selected.content());
        }
        let files = backend
            .emit_top_files_with_options(&design, "Top", &options, None)
            .unwrap();
        for file in files.files() {
            check_map(file.module_map(), file.content());
            assert_eq!(file.symbols(), file.module_map().symbols());
        }
        let global = selected.modules()[1].symbols()[0].start_byte();
        let local = files.files()[1].symbols()[0].start_byte();
        assert!(local < global);
    }
}
