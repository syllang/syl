use syl_hir::MirPattern;
use syl_sema::SemanticSession;
use syl_sema::ir::const_mir::{ConstEvalEnv, ConstExpr, ConstMirBuilder, ConstValue};
use syl_span::Span;
use syl_syntax::SourceParser;

fn convert(name: &str, width: Option<u64>, value: ConstExpr) -> ConstExpr {
    ConstExpr::conversion(name, width, value, Span::new(4, 7)).unwrap()
}

#[test]
fn wide_values_have_fixed_layout_and_preserve_little_endian_limbs() {
    let files = [SourceParser::new("const A = 1").parse_file().unwrap()];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    let program = ConstMirBuilder::new(checked.tir().unwrap().design())
        .build()
        .unwrap();
    let mut env = ConstEvalEnv::default();
    let mut evaluator = program.evaluator();
    let mut evaluate = |expr| evaluator.expr_value(&expr, &mut env).unwrap();
    let span = Span::new(1, 3);
    let literal = ConstExpr::integer(u128::MAX - 1, span);
    let signed = convert("SInt", Some(128), literal);
    let ConstValue::Word(word) = evaluate(convert("resize", Some(257), signed)) else {
        panic!("expected a 257-bit word");
    };
    assert_eq!(word.width(), 257);
    assert!(word.is_signed());
    assert_eq!(
        word.limbs(),
        &[u64::MAX - 1, u64::MAX, u64::MAX, u64::MAX, 1]
    );
    assert_eq!(
        word.matches_pattern(&MirPattern::NegativeInt(2, span)),
        Some(true)
    );
    assert_eq!(
        word.matches_pattern(&MirPattern::Int(u64::MAX - 1, span)),
        Some(false)
    );
    let value = ConstExpr::word(word.clone(), span);
    let ConstValue::Word(unsigned) = evaluate(convert("as_uint", None, value.clone())) else {
        panic!("expected a reinterpreted word");
    };
    assert!(!unsigned.is_signed());
    assert_eq!(unsigned.limbs(), word.limbs());
    assert!(std::ptr::eq(unsigned.limbs(), word.limbs()));
    assert_ne!(unsigned, word);
    assert_eq!(
        evaluate(convert("truncate", Some(8), value)),
        ConstValue::Nat(254)
    );
    let ConstValue::Word(zero) = evaluate(convert("UInt", Some(65), ConstExpr::nat(0, span)))
    else {
        panic!("zero must still have its declared width");
    };
    assert!(zero.is_zero());
    assert_eq!(zero.limbs(), &[0, 0]);
}

#[test]
fn oversized_materialization_and_untyped_large_naturals_fail_before_allocation() {
    let files = [SourceParser::new("const A=1").parse_file().unwrap()];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    let program = ConstMirBuilder::new(checked.tir().unwrap().design())
        .build()
        .unwrap();
    let mut env = ConstEvalEnv::default();
    let mut evaluator = program.evaluator();
    let span = Span::new(1, 2);
    let literal = ConstExpr::integer(u128::MAX, span);
    assert!(evaluator.expr_value(&literal, &mut env).is_err());
    for width in [(1 << 20) + 1, u64::MAX] {
        let expr = convert("Bits", Some(width), literal.clone());
        let error = evaluator.expr_value(&expr, &mut env).unwrap_err();
        let diagnostic = error.diagnostic();
        assert_eq!(
            diagnostic.code.as_deref(),
            Some("E_MIDDLE_CONST_WORD_LIMIT")
        );
        assert_eq!(diagnostic.span, Span::new(4, 7));
        assert!(diagnostic.message.contains(&width.to_string()));
    }
}

#[test]
fn narrow_conversions_keep_inline_bits_and_extend_the_correct_source_bit() {
    let files = [SourceParser::new("const A=1").parse_file().unwrap()];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    let program = ConstMirBuilder::new(checked.tir().unwrap().design())
        .build()
        .unwrap();
    let mut env = ConstEvalEnv::default();
    let mut evaluator = program.evaluator();
    for width in [1, 8, 63, 64] {
        let high = 1_u64 << (width - 1);
        let source = ConstExpr::nat(high, Span::new(4, 7));
        for (kind, op, expected) in [
            ("UInt", "sext", high.wrapping_neg()),
            ("UInt", "resize", high),
            ("SInt", "resize", high.wrapping_neg()),
            ("SInt", "zext", high),
        ] {
            let arg = convert(kind, Some(width), source.clone());
            let to_64 = convert(op, Some(64), arg.clone());
            let to_65 = convert(op, Some(65), arg);
            assert_eq!(
                evaluator.expr_value(&to_64, &mut env).unwrap(),
                ConstValue::Nat(expected)
            );
            let ConstValue::Word(word) = evaluator.expr_value(&to_65, &mut env).unwrap() else {
                panic!("expected a 65-bit result");
            };
            let sign = op == "sext" || (kind == "SInt" && op == "resize");
            assert_eq!(word.limbs(), &[expected, u64::from(sign)]);
            assert_eq!(word.is_signed(), kind == "SInt");
        }
    }
}
