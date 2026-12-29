use super::*;

#[test]
fn symbolic_expressions_escape_only_standalone_keywords() {
    for (input, expected) in [
        ("type", r"\type "),
        (
            "(type + type$nat) * signed",
            r"(\type  + type$nat) * \signed ",
        ),
        (r"$bits(\wire ) + wire", r"$bits(\wire ) + \wire "),
        (r#""input\".hex" + input"#, r#""input\".hex" + \input "#),
        (
            "/* priority */ (a ? output : b)",
            r"/* priority */ (a ? \output  : b)",
        ),
    ] {
        let rendered = symbolic(input);
        assert_eq!(rendered, expected);
        assert_eq!(symbolic(&rendered), expected);
    }
    for input in [
        "p$wire + begin_0 + $signed(x)",
        "4'hface",
        r#""wire.hex""#,
        r"\end ",
        "/* priority */",
        "0",
    ] {
        assert!(matches!(symbolic(input), Cow::Borrowed(_)), "{input}");
    }
}
