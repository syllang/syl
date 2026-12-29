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

fn missing(source: &str, port: &str) -> SemanticOutput {
    let output = check(source);
    let [error] = output.diagnostics() else {
        panic!("{source}\n{:?}", output.diagnostics());
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_MISSING_INPUT"),
        "{source}\n{error:?}"
    );
    assert!(error.message.contains(port), "{error:?}");
    let [decl] = error.related.as_slice() else {
        panic!("missing declaration location: {error:?}");
    };
    assert!(
        source[decl.span.start..decl.span.end].starts_with(port),
        "{decl:?}"
    );
    assert!(error.span.start > decl.span.end);
    output
}

#[test]
fn returning_an_instance_result_does_not_supply_its_inputs() {
    let source = "cell Add(a: in UInt<8>, b: in UInt<8>) -> sum: UInt<8> { sum := a + b }
                  cell Top(x: in UInt<8>) -> y: UInt<8> { let v = place Add(a: x) y := v }";
    let output = missing(source, "b");
    let error = &output.diagnostics()[0];
    assert_eq!(&source[error.span.start..error.span.end], "Add");
    assert!(error.message.contains("Add"));
    accepts(&source.replace("a: x", "a: x, b: x"));
}

#[test]
fn missing_input_checks_follow_named_and_positional_binding_for_cells_and_externs() {
    let prelude = "cell Gate(y:out Bit, a:in Bit, b:in Bit) { y := a and b }";
    let top =
        |args: &str| format!("{prelude} cell Top(x:in Bit, y:out Bit) {{ place Gate({args}) }}");
    missing(&top("y, b:x"), "a");
    missing(&top("a:x, y"), "b");
    accepts(&top("a:x, y, x"));
    accepts(&format!(
        "{prelude} cell Top(x:in Bit) {{ place Gate(a:x, b:x) }}"
    ));
    missing(
        "extern cell Block<T>(d:in T, q:out T) cell Top(q:out Bit) { place Block<Bit>(q:q) }",
        "d",
    );
    missing(
        "cell Watch(clk:in Clock) {} cell Top(clk:in Clock) { place Watch() }",
        "clk",
    );
}

const VIEWS: &str = r#"
interface Link<T> {
    data:T ready:Bit
    view source { out data in ready }
    view monitor { in data }
    view send { out data }
    view line { inout data }
    view shared { inout data in ready }
}
"#;

#[test]
fn omitted_view_uses_field_directions_including_arrays_and_reverse_handshakes() {
    for ty in [
        "in Link<Bit>.source",
        "out Link<Bit>.monitor",
        "in [2] Link<Bit>.source",
        "in Link<Bit>.shared",
    ] {
        missing(
            &format!("{VIEWS} extern cell Child(bus:{ty}) cell Top() {{ place Child() }}"),
            "bus",
        );
    }
    accepts(&format!(
        "{VIEWS} extern cell Child(tx:in Link<Bit>.send, pin:in Link<Bit>.line, io:inout Bit)
                      cell Top() {{ place Child() }}"
    ));
}

#[test]
fn malformed_supplied_arguments_keep_their_original_diagnostics() {
    for (args, code) in [
        ("bad:x", "E_MIDDLE_UNKNOWN_PARAMETER"),
        ("a:x, a:x", "E_MIDDLE_DUPLICATE_ARGUMENT"),
    ] {
        let source = format!(
            "cell Pair(a:in Bit,b:in Bit) {{}} cell Top(x:in Bit) {{ place Pair({args}) }}"
        );
        let output = check(&source);
        assert_eq!(output.diagnostics()[0].code.as_deref(), Some(code));
    }
}
