use super::*;
use crate::eir::{EirCellExpansion, EirConnection, EirPortDomain};
use syl_sema::{OpaqueItemKind, OpaqueItemSummary, SummaryPath};
use syl_span::Span;

fn origin() -> EirOrigin {
    EirOrigin::new(Span::default(), Vec::new())
}

fn input(name: &str, width: &str) -> EirPort {
    EirPort::new(EirDirection::In, width, name, origin())
}

fn signal(name: &str) -> EirItem {
    EirItem::Signal {
        domain: EirPortDomain::Data,
        width: "1".into(),
        name: name.into(),
        activity: EirSignalActivity::Required,
        origin: origin(),
    }
}

fn indexed_instance(index: &str) -> EirItem {
    let actual = EirExpr::index(EirExpr::ident("bus"), EirExpr::ident(index));
    EirItem::Instance(EirInstance::new(
        "Consumer",
        Vec::new(),
        index,
        index,
        vec![EirConnection::new("x", actual)],
        origin(),
    ))
}

fn index_names(facts: &EirDesignFacts) -> Vec<&str> {
    facts
        .reads()
        .iter()
        .filter_map(|read| match read.source_place() {
            EirPlace::Ident(name) => Some(name.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn projection_indices_read_only_hardware_visible_at_the_instance() {
    let modules = [
        EirModule::new_extern("Consumer", Vec::new(), vec![input("x", "1")]),
        EirModule::new("Other", Vec::new(), Vec::new(), vec![signal("unrelated")]),
        EirModule::new(
            "Top",
            Vec::new(),
            vec![input("bus", "8"), input("idx", "3")],
            vec![
                indexed_instance("idx"),
                indexed_instance("unrelated"),
                indexed_instance("later"),
                signal("later"),
                indexed_instance("later"),
                EirItem::StaticParam {
                    name: "constant".into(),
                    value: EirExpr::Int(1),
                    origin: origin(),
                },
                indexed_instance("constant"),
                EirItem::Storage {
                    name: "state".into(),
                    width: "1".into(),
                    origin: origin(),
                },
                indexed_instance("state"),
                EirItem::CellExpansion(EirCellExpansion::new(
                    "Inner",
                    "inner",
                    vec![signal("inner_idx"), indexed_instance("inner_idx")],
                )),
            ],
        ),
    ];
    let summary = OpaqueItemSummary::builder(OpaqueItemKind::PrecompiledCell, "Consumer")
        .consumed_field(SummaryPath::new("x"))
        .build();
    // Both signature inference and a supplied summary use the same scope.
    for table in [OpaqueSummaryTable::new(), [summary].into_iter().collect()] {
        let facts = EirFactCollector::collect(&modules, &table).unwrap();
        let indices = index_names(&facts);
        assert_eq!(indices, ["idx", "later", "state", "inner_idx"]);
        assert_eq!(facts.reads().len(), 7 + indices.len());
    }
}

#[test]
fn explicitly_open_outputs_have_no_driver_or_read_in_the_parent() {
    let instance = EirInstance::new(
        "Vendor",
        vec![],
        "v",
        "v",
        vec![EirConnection::new("d", EirExpr::ident("data"))],
        origin(),
    )
    .with_open_outputs(vec!["debug".into()]);
    let modules = [
        EirModule::new_extern(
            "Vendor",
            vec![],
            vec![
                input("d", "1"),
                EirPort::new(EirDirection::Out, "1", "debug", origin()),
            ],
        ),
        EirModule::new(
            "Top",
            vec![],
            vec![input("data", "1")],
            vec![EirItem::Instance(instance)],
        ),
    ];
    let summary = OpaqueItemSummary::builder(OpaqueItemKind::PrecompiledCell, "Vendor")
        .consumed_field(SummaryPath::new("d"))
        .driven_field(SummaryPath::new("debug"))
        .build();
    for table in [OpaqueSummaryTable::new(), [summary].into_iter().collect()] {
        let facts = EirFactCollector::collect(&modules, &table).unwrap();
        assert!(facts.drives().is_empty());
        assert_eq!(index_names(&facts), ["data"]);
    }
    let invalid_summary = OpaqueItemSummary::builder(OpaqueItemKind::PrecompiledCell, "Vendor")
        .consumed_field(SummaryPath::new("debug"))
        .build();
    let table = [invalid_summary].into_iter().collect();
    assert!(EirFactCollector::collect(&modules, &table).is_err());
}

#[test]
fn signature_inout_records_a_read_and_an_unknown_drive_enable() {
    let pad = EirPort::new(EirDirection::InOut, "1", "io", origin());
    let instance = EirInstance::new(
        "Pad",
        vec![],
        "p",
        "p",
        vec![EirConnection::new("io", EirExpr::ident("bus"))],
        origin(),
    );
    let modules = [
        EirModule::new_extern("Pad", vec![], vec![pad]),
        EirModule::new(
            "Top",
            vec![],
            vec![],
            vec![signal("bus"), EirItem::Instance(instance)],
        ),
    ];
    let facts = EirFactCollector::collect(&modules, &OpaqueSummaryTable::new()).unwrap();
    assert_eq!(facts.reads().len(), 1);
    assert_eq!(facts.drives().len(), 1);
    let bus = EirPlace::Ident("bus".into());
    assert_eq!(facts.reads()[0].source_place(), &bus);
    assert_eq!(facts.drives()[0].target_place(), &bus);
    assert!(matches!(
        facts.drives()[0].value(),
        Some(EirExpr::Unsupported { .. })
    ));
}

fn conditional(label: &str, then_items: Vec<EirItem>, else_items: Vec<EirItem>) -> EirItem {
    EirItem::SymbolicStaticIf {
        cond: EirExpr::ident("ENABLE"),
        label: label.into(),
        then_items,
        else_items,
        origin: origin(),
    }
}

#[test]
fn guarded_hardware_indices_leave_scope_and_parent_names_are_restored() {
    let modules = [
        EirModule::new_extern("Consumer", Vec::new(), vec![input("x", "1")]),
        EirModule::new(
            "Top",
            Vec::new(),
            vec![input("bus", "8")],
            vec![
                signal("outer"),
                conditional(
                    "branch",
                    vec![
                        signal("local"),
                        conditional(
                            "nested",
                            vec![signal("nested_idx"), indexed_instance("local")],
                            vec![indexed_instance("nested_idx")],
                        ),
                        indexed_instance("outer"),
                    ],
                    vec![indexed_instance("local"), indexed_instance("outer")],
                ),
                EirItem::SymbolicStaticFor {
                    label: "loop".into(),
                    index: "outer".into(),
                    start: EirExpr::Int(0),
                    end: EirExpr::ident("N"),
                    origin: origin(),
                    items: vec![
                        indexed_instance("outer"),
                        signal("temp"),
                        indexed_instance("temp"),
                    ],
                    source_index: "outer".into(),
                },
                indexed_instance("temp"),
                indexed_instance("outer"),
            ],
        ),
    ];
    let facts = EirFactCollector::collect(&modules, &OpaqueSummaryTable::new()).unwrap();
    assert_eq!(
        index_names(&facts),
        ["local", "outer", "outer", "temp", "outer"]
    );
}

#[test]
fn packed_shadow_does_not_change_the_enclosing_memory_address_role() {
    let modules = [
        EirModule::new_extern("Consumer", Vec::new(), vec![input("x", "1")]),
        EirModule::new(
            "Top",
            Vec::new(),
            vec![input("addr", "1")],
            vec![
                EirItem::MemoryDecl {
                    init: Vec::new(),
                    init_file: None,
                    name: "bus".into(),
                    elem_width: "1".into(),
                    depth: "2".into(),
                    origin: origin(),
                },
                indexed_instance("addr"),
                conditional(
                    "branch",
                    vec![signal("bus"), indexed_instance("addr")],
                    vec![],
                ),
                indexed_instance("addr"),
            ],
        ),
    ];
    let facts = EirFactCollector::collect(&modules, &OpaqueSummaryTable::new()).unwrap();
    let reads = facts
        .reads()
        .iter()
        .map(|r| r.source_place().to_expr().fact_key())
        .collect::<Vec<_>>();
    assert_eq!(
        reads,
        ["addr", "bus", "addr", "idx(bus,addr)", "addr", "bus"]
    );
}
