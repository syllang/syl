use super::*;

#[test]
fn comparison_lookahead_stays_within_an_operand() {
    for (expression, operator) in [
        ("(a < 3) && (b > (1))", BinaryOp::AndAnd),
        ("a < 3 and b > (1)", BinaryOp::AndWord),
        ("a < 3 or b > (1)", BinaryOp::OrWord),
        ("(a[3] < 1) && (b > (0))", BinaryOp::AndAnd),
    ] {
        let expr = SourceParser::new(expression).parse_expr().unwrap();
        assert!(
            matches!(
                expr,
                Expr::Binary { op, .. } if op == operator
            ),
            "{expression} parsed as {expr:?}"
        );
        let source = format!("cell C() {{ assert({expression}) }}");
        SourceParser::new(&source).parse_file().unwrap();
    }
}

#[test]
fn comparisons_inside_parameter_defaults_stay_inside_their_parentheses() {
    let source = "cell Config<N: nat = 4, SMALL: bool = (N < 16),>() {}\n";
    SourceParser::new(source).parse_file().unwrap();
    for shift in [">> 1", ">>> (1)"] {
        let shifted = format!("cell Config<N: nat = 8 {shift},>() {{}}\n");
        SourceParser::new(&shifted).parse_file().unwrap();
    }
}

#[test]
fn comparisons_inside_array_lengths_do_not_close_generic_arguments() {
    for expression in [
        "f<UInt<8>, [n + 1] Bit>(x)",
        "f<[width(n > 0)] Bit>(x)",
        "f<[width(n < 1)] UInt<8>>(x)",
        "f<sub.Word<[n * 2] Bit>>(x)",
    ] {
        let source = format!("cell C() {{ y := {expression} }}");
        SourceParser::new(&source).parse_file().unwrap();
    }
}
