use std::collections::HashMap;

use syl_span::Span;

use super::{MirConstExpr, MirTypeRef};

#[test]
fn const_substitution_preserves_multi_segment_type_paths() {
    let span = Span::new(4, 9);
    let expr = MirConstExpr::ident_expr("N".to_string(), span);

    let mut replacements = HashMap::new();
    replacements.insert(
        "N".to_string(),
        MirTypeRef::path_type(vec!["pkg".to_string(), "WIDTH".to_string()], span),
    );

    let substituted = expr.subst_type_vars(&replacements);

    assert_eq!(substituted, expr);
    assert_eq!(substituted.ident(), Some("N"));
}

#[test]
fn const_substitution_still_accepts_single_segment_type_paths() {
    let span = Span::new(11, 17);
    let expr = MirConstExpr::ident_expr("N".to_string(), span);

    let mut replacements = HashMap::new();
    replacements.insert(
        "N".to_string(),
        MirTypeRef::path_type(vec!["8".to_string()], span),
    );

    let substituted = expr.subst_type_vars(&replacements);

    assert_eq!(substituted, MirConstExpr::nat(8, span));
    assert_eq!(substituted.nat_value(), Some(8));
}

#[test]
fn symbolic_nat_arguments_keep_nested_math_through_substitution() {
    use crate::{ExprId, HirBodyExpr, HirExprNode};
    let span = Span::new(11, 17);
    let expr = |node| HirBodyExpr {
        id: ExprId::new(0),
        node,
        span,
    };
    let path = |name: &str| MirTypeRef::path_type(vec![name.into()], span);
    let plus_one = expr(HirExprNode::Binary {
        op: syl_syntax::BinaryOp::Add,
        left: Box::new(expr(HirExprNode::Ident("N".into()))),
        right: Box::new(expr(HirExprNode::Int(1))),
    });
    let width = MirTypeRef::nat_argument(&plus_one).unwrap();
    let deferred = width.subst(&HashMap::from([(
        "N".into(),
        MirTypeRef::generic_type(path("clog2"), vec![path("M")], span),
    )]));
    let nested = width.subst(&HashMap::from([("N".into(), deferred)]));
    let value = nested.nat_expr().unwrap();
    assert_eq!(value.eval_nat(&|_| None), None);
    assert_eq!(value.eval_nat(&|name| (name == "M").then_some(9)), Some(6));
    assert_eq!(
        width.nat_expr().unwrap().eval_nat(&|_| Some(u64::MAX)),
        None
    );
    assert!(MirTypeRef::nat_argument(&expr(HirExprNode::Bool(true))).is_none());
}

#[test]
fn caller_names_stay_bound_when_a_width_becomes_an_array_length() {
    let span = Span::new(4, 9);
    let width = MirTypeRef::nat_expression(MirConstExpr::ident_expr("M".into(), span));
    let array = MirTypeRef::array_type(
        MirConstExpr::ident_expr("N".into(), span),
        MirTypeRef::path_type(vec!["Bit".into()], span),
        span,
    );
    let first = array.subst(&[("N".into(), width)].into());
    let second = first.subst(&[("M".into(), MirTypeRef::path_type(vec!["2".into()], span))].into());
    let (len, _) = second.array().unwrap();
    assert_eq!(len.bound_ident(), Some("M"));
    assert_eq!(len.eval_nat(&|_| Some(2)), None);
}

#[test]
fn natural_intrinsics_check_the_result_kind_and_arity() {
    let span = Span::new(4, 9);
    let three = || MirConstExpr::nat(3, span);
    let two = || MirConstExpr::nat(2, span);
    let width = MirConstExpr::nat_builtin("min", vec![three(), two()], span).unwrap();
    assert_eq!(width.eval_nat(&|_| None), Some(2));
    for name in ["min", "max", "is_pow2", "unknown"] {
        assert!(MirConstExpr::nat_builtin(name, vec![three()], span).is_none());
    }
}
