use std::cell::Cell;
use syl_hir::{DefId, HirStmt};
use syl_sema::ir::const_mir::ConstValue;
use syl_sema::ir::const_mir::assembly::{Limits, StaticError, StaticEval};
use syl_sema::{SemanticSession, tir::TirDesign};
use syl_span::{SourceId, Span};
use syl_syntax::SourceParser;

fn checked(source: &str, check: impl FnOnce(&TirDesign)) {
    let files = [SourceParser::new_in(source, SourceId::new(0))
        .parse_file()
        .unwrap()];
    let output = SemanticSession::new(&files).check();
    assert!(
        output.diagnostics().is_empty(),
        "{:?}",
        output.diagnostics()
    );
    check(output.tir().unwrap().design());
}

fn id(tir: &TirDesign, name: &str) -> DefId {
    let [id] = tir.hir().def_names()[name].as_slice() else {
        panic!("ambiguous {name}")
    };
    *id
}

const CPU: &str = r#"
struct Unit { lane: nat, reads: nat, enabled: bool }
const ADD4: Unit = Unit {lane: 1, reads: 2, enabled: true}
const MUL: Unit = Unit {lane: 1, reads: 2, enabled: true}
const ALU: Unit = Unit {lane: 0, reads: 1, enabled: false}
cell Add4(a: in UInt<32>, b: in UInt<32>, y: out UInt<32>) {
    y := a + b
}
cell Multiply(a: in UInt<64>, b: in UInt<64>, y: out UInt<64>) {
    y := a * b
}
cell Bypass(a: in UInt<32>, y: out UInt<32>) {
    y := a
}
"#;

#[test]
fn constant_phase_and_owner_are_required() {
    checked(CPU, |tir| {
        let mut eval = StaticEval::new(tir, Limits::default(), &|| false);
        let add = id(tir, "ADD4");
        let expr = &tir.hir().consts()[&add].value;
        assert!(matches!(
            eval.constant(add, expr).unwrap(),
            ConstValue::Struct(_)
        ));
        assert!(matches!(
            eval.constant(id(tir, "MUL"), expr),
            Err(StaticError::NotConstant(_))
        ));
        let cell = id(tir, "Bypass");
        let body = &tir.hir().callables()[&cell].callable_item().unwrap().body;
        let HirStmt::Drive { value, .. } = &body.stmts[0] else {
            panic!()
        };
        let err = eval.constant(cell, value).unwrap_err();
        assert!(matches!(err, StaticError::NotConstant(_)));
        assert_eq!(&CPU[err.span().start..err.span().end], "a");
    });
}

#[test]
fn limits_apply_across_stages_and_cannot_be_reset_by_calls() {
    checked(CPU, |tir| {
        let at = Span::new(4, 5);
        let mut eval = StaticEval::new(tir, Limits::new(100, 3, 1), &|| false);
        let rows = eval.records(at, [1, 2]).unwrap();
        assert!(matches!(
            eval.map(&rows, |x| x + 1),
            Err(StaticError::Exhausted("record", _))
        ));
        let decl = id(tir, "Add4");
        eval.declaration(decl, at).unwrap();
        assert!(matches!(
            eval.declaration(decl, at),
            Err(StaticError::Exhausted("instance", _))
        ));
        assert!(matches!(
            eval.declaration(id(tir, "ADD4"), at),
            Err(StaticError::InvalidDeclaration(_))
        ));
        let mut eval = StaticEval::new(tir, Limits::new(2, 100, 100), &|| false);
        let add = id(tir, "ADD4");
        let expr = &tir.hir().consts()[&add].value;
        assert!(matches!(
            eval.constant(add, expr),
            Err(StaticError::Exhausted("step", _))
        ));
        assert!(matches!(
            eval.records(at, [1]),
            Err(StaticError::Exhausted("step", _))
        ));
        let mut eval = StaticEval::new(tir, Limits::new(100, 2, 1), &|| false);
        assert!(matches!(
            eval.records(at, 0..),
            Err(StaticError::Exhausted("record", _))
        ));
    });
}

#[test]
fn cancellation_is_checked_inside_mir_and_during_each_traversal() {
    checked(CPU, |tir| {
        let polls = Cell::new(0);
        let threshold = Cell::new(3);
        let cancel = || {
            polls.set(polls.get() + 1);
            polls.get() >= threshold.get()
        };
        let mut eval = StaticEval::new(tir, Limits::default(), &cancel);
        let add = id(tir, "ADD4");
        let expr = &tir.hir().consts()[&add].value;
        // The first stop is during lowering, the second during MIR evaluation.
        for stop in [3, 7] {
            polls.set(0);
            threshold.set(stop);
            assert!(matches!(
                eval.constant(add, expr),
                Err(StaticError::Cancelled(_))
            ));
            assert_eq!(polls.get(), stop);
        }
        threshold.set(3);
        let at = expr.span();
        polls.set(0);
        let rows = StaticEval::new(tir, Limits::default(), &|| false)
            .records(at, [1, 2, 3])
            .unwrap();
        assert!(matches!(
            eval.filter(&rows, |_| false),
            Err(StaticError::Cancelled(_))
        ));
        assert_eq!(polls.get(), 3);
        assert!(matches!(
            eval.records::<u64>(at, []),
            Err(StaticError::Cancelled(_))
        ));
    });
}

#[test]
fn cpu_uses_one_record_type_and_heterogeneous_cell_signatures() {
    let source = format!(
        "{CPU}
    struct Other {{ lane: nat, reads: nat, enabled: bool }}
    const SHADOW: Other = Other {{ lane: 0, reads: 2, enabled: true }}
    const COUNT: nat = 4"
    );
    checked(&source, |tir| {
        let mut eval = StaticEval::new(tir, Limits::default(), &|| false);
        let unit = id(tir, "Unit");
        let at = tir.hir().def(unit).unwrap().span;
        let mut rows = vec![];
        for (name, cell) in [("ADD4", "Add4"), ("MUL", "Multiply"), ("ALU", "Bypass")] {
            let value = id(tir, name);
            let span = tir.hir().consts()[&value].span;
            let record = eval.record(value, Some(unit), span).unwrap();
            let target = eval.declaration(id(tir, cell), span).unwrap();
            assert_eq!(target.at(), span);
            assert_eq!(
                target.definition(),
                tir.hir().def(target.def()).unwrap().span
            );
            assert_eq!(target.path().leaf(), Some(cell));
            rows.push((record, target));
        }
        let rows = eval.records(at, rows).unwrap();
        assert_eq!(rows.rows()[0].1.params().len(), 3);
        assert_eq!(rows.rows()[2].1.params().len(), 2);
        let enabled = eval
            .filter(&rows, |(u, _)| {
                u.field_value("enabled") == Some(&ConstValue::Bool(true))
            })
            .unwrap();
        let groups = eval
            .group_by(&enabled, |(u, _)| u.field_value("lane").unwrap().clone())
            .unwrap();
        assert_eq!(groups.len(), 1);
        let reads = eval
            .map(&groups[&ConstValue::Nat(1)], |(u, _)| {
                let Some(ConstValue::Nat(reads)) = u.field_value("reads") else {
                    panic!()
                };
                *reads
            })
            .unwrap();
        assert_eq!(eval.fold(&reads, 0, |sum, value| sum + value).unwrap(), 4);
        for name in ["COUNT", "SHADOW", "Bypass"] {
            let err = eval.record(id(tir, name), Some(unit), at).unwrap_err();
            assert!(matches!(err, StaticError::InvalidRecord(_)));
            assert_eq!(err.span(), at);
        }
    });
}

#[test]
fn dma_uses_checked_placements_and_empty_or_singleton_channels() {
    use syl_hir::{HirExprNode, HirResolution};
    let source = r#"
        struct Channel { index: nat, beats: nat }
        fn burst(n:nat) -> nat { n * 4 }
        const RX: Channel = Channel { index: 3, beats: burst(2) }
        cell Writer(data: in UInt<8>, bus: out UInt<8>) { bus := data }
        cell Dma(data: in UInt<8>, bus: out UInt<8>) {
            place Writer(data: data, bus: bus)
        }
    "#;
    checked(source, |tir| {
        let mut eval = StaticEval::new(tir, Limits::default(), &|| false);
        let root = id(tir, "Dma");
        let body = &tir.hir().callables()[&root].callable_item().unwrap().body;
        let place = body.tail.as_deref().unwrap();
        let HirExprNode::Place { callee, .. } = &place.node else {
            panic!()
        };
        let HirResolution::Def(def) = tir.hir().expr_resolutions()[&callee.id()] else {
            panic!()
        };
        let writer = eval.declaration(def, callee.span()).unwrap();
        assert_eq!(writer.def(), id(tir, "Writer"));
        assert_ne!(writer.definition(), writer.at());
        let rx = eval.record(id(tir, "RX"), None, place.span()).unwrap();
        assert_eq!(rx.kind().def(), id(tir, "Channel"));
        let rows = eval.records(body.span, [(rx, writer)]).unwrap();
        for (channel, expected) in [(2, 0), (3, 8)] {
            let selected = eval
                .filter(&rows, |(ch, _)| {
                    ch.field_value("index") == Some(&ConstValue::Nat(channel))
                })
                .unwrap();
            let groups = eval.group_by(&selected, |(_, decl)| decl.def()).unwrap();
            assert_eq!(groups.len(), usize::from(channel == 3));
            let beats = eval
                .map(&selected, |(ch, _)| {
                    let Some(ConstValue::Nat(n)) = ch.field_value("beats") else {
                        panic!()
                    };
                    *n
                })
                .unwrap();
            assert_eq!(eval.fold(&beats, 0, |sum, b| sum + b).unwrap(), expected);
        }
    });
}

#[test]
fn unspecialized_identity_cannot_key_a_generic_row() {
    checked(
        "struct Request<T> { count:T } const A = Request<nat>{ count:2 } const B = Request<bool>{ count:true }",
        |tir| {
            let mut eval = StaticEval::new(tir, Limits::default(), &|| false);
            for name in ["A", "B"] {
                let def = id(tir, name);
                let at = tir.hir().consts()[&def].span;
                assert!(matches!(
                    eval.record(def, None, at),
                    Err(StaticError::InvalidRecord(_))
                ));
            }
        },
    );
}
