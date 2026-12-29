use super::{EirExpr as Expr, LoopEndpoint, Op, StaticComparison};
use crate::specialization::{Bindings, ParamValue, number};

#[test]
fn endpoint_order_matches_static_evaluation_including_maximum_natural_extents() {
    let i = Expr::ident("i");
    let n = Expr::ident("N");
    let terms = [
        i.clone(),
        Expr::binary(Op::Add, i.clone(), Expr::Int(1)),
        Expr::binary(Op::Add, Expr::Int(1), i.clone()),
        n.clone(),
        Expr::binary(Op::Sub, n, Expr::Int(1)),
        Expr::Int(0),
        Expr::Int(1),
        Expr::Int(u64::MAX),
    ];
    for length in [1, 2, 4, 1 << 32, u64::MAX] {
        for (point, index) in [
            (LoopEndpoint::First, 0),
            (LoopEndpoint::Last { end: "N" }, length - 1),
        ] {
            let bindings = Bindings::from([
                ("i".into(), ParamValue::Nat(index)),
                ("N".into(), ParamValue::Nat(length)),
            ]);
            for left in &terms {
                for right in &terms {
                    for op in [Op::Eq, Op::NotEq, Op::Lt, Op::LtEq, Op::Gt, Op::GtEq] {
                        let comparison = StaticComparison::parse(op, left, right).unwrap();
                        if let Some(value) = comparison.at("i", point) {
                            let expr = Expr::binary(op, left.clone(), right.clone()).fact_key();
                            assert_eq!(
                                number(&expr, &bindings).unwrap() != 0,
                                value,
                                "{expr} at i={index}, N={length}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn unrelated_symbols_and_arithmetic_outside_the_endpoint_domain_stay_unknown() {
    let point = LoopEndpoint::Last { end: "N" };
    for expr in [
        Expr::ident("M"),
        Expr::ident("j"),
        Expr::binary(Op::Sub, Expr::ident("i"), Expr::Int(1)),
        Expr::binary(Op::Add, Expr::ident("N"), Expr::Int(1)),
        Expr::binary(Op::Mul, Expr::ident("i"), Expr::Int(2)),
    ] {
        let result = StaticComparison::parse(Op::Lt, &expr, &Expr::ident("N"))
            .and_then(|comparison| comparison.at("i", point));
        assert_eq!(result, None);
    }
}
