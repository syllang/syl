use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn accepts(source: &str) {
    let files = [SourceParser::new(source).parse_file().unwrap()];
    let diagnostics = SemanticSession::new(&files).diagnostics();
    assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
}

fn rejects(source: &str, primary: &str, related: &str) {
    let files = [SourceParser::new(source).parse_file().unwrap()];
    let diagnostics = SemanticSession::new(&files).diagnostics();
    let [error] = diagnostics.as_slice() else {
        panic!("{source}\n{diagnostics:?}");
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_INVALID_CONST_BINARY"),
        "{source} {error:?}"
    );
    assert_eq!(&source[error.span.start..error.span.end], primary);
    let [cause] = error.related.as_slice() else {
        panic!("{error:?}");
    };
    assert_eq!(&source[cause.span.start..cause.span.end], related);
    assert!(cause.message.contains("zero"));
}

#[test]
fn selected_division_and_remainder_by_zero_keep_the_cause_across_aliases() {
    for op in ["/", "%"] {
        for ty in ["UInt<8>", "SInt<65>", "UInt<256>"] {
            let prefix = format!("fn keep(v:{ty})->{ty}{{v}}");
            let inputs = format!("const A:{ty}=7 const Zero:{ty}=0");
            let expr = format!("A {op} Zero");
            rejects(
                &format!("{prefix} {inputs} const X=keep(v:{expr})"),
                "Zero",
                &expr,
            );
            for local in [false, true] {
                let declarations = format!(
                    "{inputs} const Temp:{ty}={expr} const Alias=(Temp) const X=keep(Alias)"
                );
                let (top, body) = if local {
                    ("", declarations.as_str())
                } else {
                    (declarations.as_str(), "")
                };
                rejects(
                    &format!("{prefix} {top} cell T()->q:{ty}{{{body} q:=X}}"),
                    "Alias",
                    "Zero",
                );
            }
        }
    }
}

#[test]
fn known_zero_expressions_and_nested_conversions_are_checked_only_when_selected() {
    let top = r#"
        fn keep(v:UInt<65>)->UInt<65>{v}
        const A:UInt<65>=1 << 64
        const Zero:UInt<65>=0
        const One:UInt<65>=1
    "#;
    rejects(
        &format!("{top} const X=keep(A / (A - A))"),
        "(A - A)",
        "A / (A - A)",
    );
    rejects(
        &format!("{top} const X=keep(resize<65>(A / Zero))"),
        "Zero",
        "resize<65>(A / Zero)",
    );
    rejects(
        &format!("{top} const X=match 1{{1=>keep(A % Zero), _=>A}}"),
        "Zero",
        "A % Zero",
    );
    for expr in [
        "keep(A / A)",
        "keep(One % A)",
        "keep(match 1{0=>A / Zero,_=>A})",
        "match 1{0=>keep(A % Zero),_=>A}",
        "select priority{true=>A,default=>keep(A / Zero)}",
    ] {
        accepts(&format!("{top} const X:UInt<65>={expr}"));
    }
}

#[test]
fn hardware_unknown_values_and_short_circuited_calls_remain_legal() {
    let source = r#"
        fn same(a:SInt<128>,b:SInt<128>)->bool{a==b}
        const A:SInt<128>=-2
        const Zero:SInt<128>=0
        const Raw:SInt<128>=A / Zero
        const Never:bool=false && same(Raw,A)
        const True:bool=true || same(A % Zero,A)
        cell T(v:in SInt<128>, x:out SInt<128>, y:out SInt<128>, z:out SInt<128>){
            const Local:SInt<128>=A % Zero
            x:=Raw
            y:=Local
            z:=v / Zero
        }
    "#;
    accepts(source);
}
