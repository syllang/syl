use super::{Bindings, EirExpr as Expr, Op, ParamValue, Range, comparison_cuts};
use Expr::Int;
use Op::{Add, Div, Mul, Sub};

fn index() -> Expr {
    Expr::ident("i")
}

fn bin(op: Op, left: Expr, right: Expr) -> Expr {
    Expr::binary(op, left, right)
}

fn cuts(left: &Expr, right: &Expr, range: Range<u64>) -> Option<Vec<u64>> {
    comparison_cuts(left, right, "i", &Bindings::new(), range)
}

#[test]
fn guard_boundaries_do_not_depend_on_the_replica_budget() {
    for (left, right, expected) in [
        (bin(Add, index(), Int(1)), 1025, vec![1024, 1025]),
        (bin(Mul, Int(2), index()), 2048, vec![1024, 1025]),
        (bin(Mul, index(), Int(2)), 2048, vec![1024, 1025]),
        (bin(Mul, index(), index()), 1048576, vec![1024, 1025]),
        (bin(Add, index(), index()), 2048, vec![1024, 1025]),
        (index(), 1024, vec![1024, 1025]),
        (bin(Div, index(), Int(2)), 512, vec![1024, 1026]),
        // The comparison changes sign, skipping equality.
        (bin(Mul, Int(2), index()), 2049, vec![1025]),
    ] {
        for end in [1500, 2002, 4096, 100_000_000] {
            for (a, b) in [(&left, &Int(right)), (&Int(right), &left)] {
                assert_eq!(cuts(a, b, 0..end).unwrap(), expected);
            }
        }
    }
}

#[test]
fn limits_are_half_open_and_cover_both_ends_of_a_plateau() {
    let quotient = bin(Div, index(), Int(3));
    for (range, expected) in [
        (0..0, vec![]),
        (5..6, vec![]),
        (2..6, vec![]),
        (2..7, vec![6]),
        (6..9, vec![]),
        (6..10, vec![9]),
        (5..10, vec![6, 9]),
        (9..12, vec![]),
    ] {
        assert_eq!(cuts(&quotient, &Int(2), range).unwrap(), expected);
    }

    let last = u64::MAX - 1;
    let shifted = bin(Add, index(), Int(1));
    assert_eq!(
        cuts(&shifted, &Int(u64::MAX), 0..u64::MAX),
        Some(vec![last])
    );
    assert_eq!(
        cuts(&Int(last - 1), &index(), last - 2..u64::MAX),
        Some(vec![last - 1, last])
    );
    let square = bin(Mul, index(), index());
    let root = (1 << 32) - 1_u64;
    assert_eq!(
        cuts(&square, &Int(root * root), 0..root + 1),
        Some(vec![root])
    );
    assert_eq!(cuts(&square, &Int(root * root), 0..root + 2), None);
}

#[test]
fn the_loop_shadows_outer_bindings_and_keeps_other_parameters() {
    let bindings = Bindings::from([
        ("i".into(), ParamValue::Nat(100)),
        ("D".into(), ParamValue::Nat(3)),
        ("K".into(), ParamValue::Nat(4)),
    ]);
    let shifted = bin(Add, Expr::ident("D"), index());
    let limit = bin(Op::Shl, Int(1), Expr::ident("K"));
    assert_eq!(
        comparison_cuts(&shifted, &limit, "i", &bindings, 0..32),
        Some(vec![13, 14])
    );
    assert_eq!(bindings["i"], ParamValue::Nat(100));
    assert_eq!(cuts(&shifted, &limit, 0..32), None);
}

#[test]
fn descending_and_saturating_natural_terms_keep_exact_boundaries() {
    let descending = bin(Sub, Int(10), index());
    assert_eq!(cuts(&index(), &descending, 0..11), Some(vec![5, 6]));
    assert_eq!(
        cuts(&bin(Div, Int(16), index()), &Int(2), 1..20),
        Some(vec![6, 9])
    );
    let clamped = Expr::mux(bin(Op::Gt, index(), Int(5)), index(), Int(5));
    let difference = bin(Sub, clamped, Int(5));
    assert_eq!(cuts(&difference, &Int(0), 0..20), Some(vec![6]));
    assert_eq!(cuts(&difference, &Int(1), 0..20), Some(vec![6, 7]));
}

#[test]
fn arithmetic_must_be_defined_for_the_whole_range() {
    for expr in [
        bin(Div, index(), Int(0)),
        bin(Div, Int(1), index()),
        bin(Div, Int(1), bin(Sub, Int(8), index())),
        bin(Sub, index(), Int(1)),
        bin(Sub, Int(7), index()),
        bin(Mul, index(), Int(u64::MAX)),
        bin(Mul, Int(0), bin(Add, Int(u64::MAX), index())),
        bin(Add, index(), bin(Div, Int(2), Int(0))),
    ] {
        assert_eq!(cuts(&expr, &Int(0), 0..9), None, "{expr:?}");
    }
}

#[test]
fn samples_are_not_proofs_for_unknown_or_nonmonotone_operands() {
    for expr in [
        bin(Op::Rem, index(), Int(2)),
        bin(Op::BitAnd, Int(1), index()),
        bin(Mul, index(), bin(Sub, Int(10), index())),
        Expr::mux(bin(Op::Eq, index(), Int(6)), Int(1), Int(0)),
        Expr::mux(bin(Op::Gt, index(), Int(4)), Int(0), index()),
        Expr::ident("i + 1"),
        Expr::ident("missing"),
        Expr::unsupported("unknown value"),
        (0..64).fold(index(), |expr, _| bin(Add, expr, Int(1))),
    ] {
        assert_eq!(cuts(&expr, &Int(1), 0..11), None, "{expr:?}");
    }
    let other = bin(Div, index(), Int(2));
    assert_eq!(cuts(&index(), &other, 0..11), None);
}

#[test]
fn composed_cuts_match_exhaustive_natural_comparisons() {
    // Compute the oracle directly, without the EIR evaluator or binary search.
    for scale in 0..5 {
        for divisor in 1..5 {
            let doubled = bin(Add, index(), index());
            let square = bin(Mul, doubled.clone(), doubled);
            let scaled = bin(Mul, Int(scale), square);
            let value = bin(Div, bin(Add, Int(3), scaled), Int(divisor));
            for bound in 0..48 {
                let order = |i: u64| ((3 + scale * (i + i) * (i + i)) / divisor).cmp(&bound);
                let expected: Vec<_> = (1..19).filter(|&i| order(i - 1) != order(i)).collect();
                assert_eq!(cuts(&value, &Int(bound), 0..19).unwrap(), expected);
            }
        }
    }
}
