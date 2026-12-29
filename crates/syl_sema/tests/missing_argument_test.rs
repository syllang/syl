use syl_sema::{SemanticOutput, SemanticSession};
use syl_syntax::SourceParser;

fn check(source: &str) -> SemanticOutput {
    let file = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[file]).check()
}

fn accepts(source: &str) {
    let output = check(source);
    assert!(
        output.diagnostics().is_empty(),
        "{source}\n{:?}",
        output.diagnostics()
    );
}

fn missing(source: &str, callee: &str, formal: &str) {
    let output = check(source);
    let [error] = output.diagnostics() else {
        panic!("{source}\n{:?}", output.diagnostics());
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_MISSING_ARGUMENT"),
        "{source}\n{error:?}"
    );
    assert_eq!(&source[error.span.start..error.span.end], callee);
    let [decl] = error.related.as_slice() else {
        panic!("missing parameter declaration: {error:?}");
    };
    assert_eq!(&source[decl.span.start..decl.span.end], formal);
}

#[test]
fn omitted_map_parameters_cannot_capture_the_callers_signals() {
    let map = "map both(a:Bit,b:Bit)->Bit=a and b";
    for body in [
        "cell Top(x:in Bit)->y:Bit { y:=both(x) }",
        "cell Top(x:in Bit,b:in Bit)->y:Bit { y:=both(a:x) }",
        "cell Top(x:in Bit)->y:Bit { signal b:Bit:=0 y:=both(x) }",
        "cell Top(x:in Bit)->y:Bit { if false { y:=both(x) } else { y:=x } }",
        "cell Top<N:bool=false>(x:in Bit)->y:Bit { if N { y:=both(x) } else { y:=x } }",
        "map unused(x:Bit)->Bit=both(x)",
        "map outer(x:Bit,b:Bit)->Bit=both(x)",
        "cell Sink(d:in Bit) {} cell Top(x:in Bit,b:in Bit) { place Sink(d:both(x)) }",
    ] {
        missing(&format!("{map} {body}"), "both", "b:Bit");
    }
    missing(
        &format!("{map} cell Top(x:in Bit,a:in Bit)->y:Bit {{y:=both(b:x)}}"),
        "both",
        "a:Bit",
    );
    missing(
        "map first(a:Bit,b:Bit)->Bit=a cell Top(x:in Bit)->y:Bit { y:=first(x) }",
        "first",
        "b:Bit",
    );
}

#[test]
fn map_methods_consume_one_receiver_and_require_the_remaining_arguments() {
    let prelude = "interface Link<T> { data:T view watch { in data } }
                   map act<T>(this s:Link<T>.watch, b:Bit, c:Bit)->Bit=b and c";
    let top = |expr: &str| {
        format!("{prelude} cell Top(v:in Link<Bit>.watch,x:in Bit,b:in Bit)->y:Bit {{ y:={expr} }}")
    };
    missing(&top("v.act(c:x)"), "v.act", "b:Bit");
    missing(&top("v.act(x)"), "v.act", "c:Bit");
    missing(&top("act<Bit>(v,c:x)"), "act<Bit>", "b:Bit");
    for call in [
        "v.act(c:x,b)",
        "v.act(b:x,c:b)",
        "act<Bit>(v,x,b)",
        "act<Bit>(b:x,v,b)",
    ] {
        accepts(&top(call));
    }
    missing(
        "bundle Pack { data:Bit } map act(this x:Pack,b:Bit)->Bit=x.data and b
             cell Top(p:in Pack,b:in Bit)->y:Bit { y:=p.act() }",
        "p.act",
        "b:Bit",
    );
}

#[test]
fn function_bodies_and_constant_initializers_point_to_the_same_parameter() {
    let prelude = "struct Point { n:nat } fn offset(this p:Point,delta:nat)->nat { p.n + delta }";
    for usage in [
        "fn caller(x:Point)->nat { x.offset() }",
        "const x = Point { n:2 } const N = x.offset()",
    ] {
        missing(&format!("{prelude} {usage}"), "x.offset", "delta:nat");
    }
    accepts(&format!(
        "{prelude} const x = Point {{ n:2 }} const N = x.offset(delta:3)"
    ));
}

#[test]
fn bad_bindings_keep_the_specific_error_and_valid_empty_maps_stay_legal() {
    accepts("map off()->Bit=0 cell Top()->y:Bit { y:=off() }");
    for (args, code) in [
        ("bad:x", "E_MIDDLE_UNKNOWN_PARAMETER"),
        ("a:x,a:x", "E_MIDDLE_DUPLICATE_ARGUMENT"),
        ("x,x,x", "E_MIDDLE_TOO_MANY_POSITIONAL_ARGS"),
    ] {
        let source = format!(
            "map both(a:Bit,b:Bit)->Bit=a and b cell Top(x:in Bit)->y:Bit {{ y:=both({args}) }}"
        );
        let output = check(&source);
        assert_eq!(output.diagnostics()[0].code.as_deref(), Some(code));
    }
}
