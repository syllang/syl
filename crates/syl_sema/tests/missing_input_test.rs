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

fn invalid_disconnect(source: &str, port: &str, reason: &str) {
    let output = check(source);
    let [error] = output.diagnostics() else {
        panic!("{source}\n{:?}", output.diagnostics());
    };
    assert_eq!(
        error.code.as_deref(),
        Some("E_MIDDLE_INVALID_DISCONNECT"),
        "{source}\n{error:?}"
    );
    assert_eq!(&source[error.span.start..error.span.end], "_");
    assert!(error.message.contains(port), "{error:?}");
    assert!(error.message.contains(reason), "{error:?}");
    let [decl] = error.related.as_slice() else {
        panic!("missing declaration location: {error:?}");
    };
    assert!(source[decl.span.start..decl.span.end].starts_with(port));
}

#[test]
fn explicit_open_binds_only_output_parameters_and_keeps_other_inputs_required() {
    let top = |args: &str| {
        format!(
            "cell Gate(a:in Bit, q:out Bit, b:in Bit) {{ q := a and b }}
             cell Top(x:in Bit) {{ place Gate({args}) }}"
        )
    };
    accepts(&top("a:x, _, x"));
    accepts(&top("q:_, x, x"));
    missing(&top("q:_, b:x"), "a");
    invalid_disconnect(&top("_, q:_, b:x"), "a", "input");
    invalid_disconnect(&top("a:x, _, _"), "b", "input");
    accepts(
        "extern cell Probe<T, N:nat=2>(bus:out [N] T) cell Top(){place Probe<UInt<8>, _>(bus:_)}",
    );
    for (ty, reason) in [
        ("in Clock", "input"),
        ("in Reset", "input"),
        ("inout Bit", "inout"),
        ("in [2] Bit", "input"),
    ] {
        invalid_disconnect(
            &format!("extern cell Dev(pin:{ty}) cell Top(){{place Dev(pin:_)}}"),
            "pin",
            reason,
        );
    }
    invalid_disconnect(
        "cell Gate(q:out Bit){q:=1} cell Top(){inplace Gate(q:_)}",
        "q",
        "inplace",
    );
}

#[test]
fn explicit_open_requires_a_nonempty_view_of_output_fields() {
    let instance = |ty: &str| {
        format!("{VIEWS} extern cell Child(bus:{ty}) cell Top() {{ place Child(bus:_) }}")
    };
    accepts(&instance("in Link<Bit>.send"));
    accepts(&instance("out [2] Link<UInt<8>>.send"));
    for (ty, reason) in [
        ("out Link<Bit>.source", "ready"),
        ("in [2] Link<Bit>.source", "ready"),
        ("out Link<Bit>.monitor", "data"),
        ("out Link<Bit>.line", "inout"),
        ("out Link<Bit>.shared", "ready"),
    ] {
        invalid_disconnect(&instance(ty), "bus", reason);
    }
    invalid_disconnect(
        "interface L { d:Bit view empty {} }
         extern cell Child(bus:out L.empty) cell Top(){place Child(bus:_)}",
        "bus",
        "no outputs",
    );
}

#[test]
fn type_substitution_and_nested_arrays_cannot_hide_reverse_view_fields() {
    for placement in ["place", "inplace"] {
        invalid_disconnect(
            &format!(
                "{VIEWS} extern cell Dev<T>(bus:out T) cell Wrap<T>() {{place Dev<T>(bus:_)}}
                 cell Top(){{{placement} Wrap<Link<Bit>.source>()}}"
            ),
            "bus",
            "view",
        );
    }
    invalid_disconnect(
        &format!(
            "{VIEWS} extern cell Dev(bus:out [2] [2] Link<Bit>.source)
             cell Top(){{place Dev(bus:_)}}"
        ),
        "bus",
        "view",
    );
}

#[test]
fn a_packed_output_cannot_conceal_a_nested_endpoint() {
    let top = |ty: &str| {
        format!(
            "{VIEWS}
            bundle Box<T> {{ payload:T }}
            interface Group<T> {{ data:T flag:Bit view send {{out data}} view status {{out flag}} }}
            extern cell Dev(bus:out {ty}) cell Top(){{place Dev(bus:_)}}"
        )
    };
    for ty in [
        "Box<Box<Link<Bit>.source>>",
        "Group<Link<Bit>.source>.send",
        "[2] Group<Box<[2] Link<Bit>.line>>.send",
    ] {
        invalid_disconnect(&top(ty), "bus", "view");
    }
    accepts(&top("Group<Link<Bit>.source>.status"));
    accepts(&top("[2] Group<Box<Box<UInt<8>>>>.send"));
}

#[test]
fn bare_open_does_not_change_name_lookup_or_invalid_argument_diagnostics() {
    accepts("extern cell Dev(d:in Bit) cell Top(_:in Bit){place Dev(d:_)}");
    accepts("extern cell Dev(q:out Bit) cell Top(_:out Bit){place Dev(q:_)}");
    for (args, code) in [
        ("bad:_", "E_MIDDLE_UNKNOWN_PARAMETER"),
        ("q:_, q:_", "E_MIDDLE_DUPLICATE_ARGUMENT"),
        ("_, _", "E_MIDDLE_TOO_MANY_POSITIONAL_ARGS"),
        ("q:(_)", "E_MIDDLE_UNRESOLVED_NAME"),
        ("q:_.data", "E_MIDDLE_UNRESOLVED_NAME"),
        ("q:miss", "E_MIDDLE_UNRESOLVED_NAME"),
    ] {
        let source = format!("extern cell Dev(q:out Bit) cell Top(){{place Dev({args})}}");
        assert_eq!(check(&source).diagnostics()[0].code.as_deref(), Some(code));
    }
    for (source, code) in [
        (
            "map m(d:Bit)->Bit=d cell Top()->y:Bit{y:=m(_)}",
            "E_MIDDLE_UNRESOLVED_NAME",
        ),
        (
            "interface L{x:Bit view src {out missing}}
             extern cell Dev(p:in L.src) cell Top(){place Dev(p:_)}",
            "E_MIDDLE_UNKNOWN_AGGREGATE_FIELD",
        ),
    ] {
        assert_eq!(check(source).diagnostics()[0].code.as_deref(), Some(code));
    }
}
