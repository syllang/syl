use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

const PRELUDE: &str = r#"
interface Flow<T> {
    payload:T valid:Bit ready:Bit
    view sink { in payload in valid out ready }
    view source { out payload out valid in ready }
    view observe { in payload in valid in ready }
    view valid_only { in valid }
    view partial { in valid out ready }
}
cell Check<T>(s:in Flow<T>.observe) {}
cell Watch<T>(s:in Flow<T>.observe) { inplace Check<T>(s:s) }
cell Accept<T>(s:in Flow<T>.sink) { s.ready := 1 }
cell Send<T>(x:in T) -> s:Flow<T>.source {
    s.payload := x
    s.valid := 1
}
cell ObserveAll<N:nat, T>(s:in [N] Flow<T>.observe) {}
cell Drive(y:out Bit) { y := 1 }
"#;

fn diagnostics(body: &str) -> Vec<syl_span::Diagnostic> {
    let source = format!("{PRELUDE}\n{body}");
    let file = SourceParser::new(&source)
        .parse_file()
        .unwrap_or_else(|e| panic!("{body}\n{e:?}"));
    SemanticSession::new(&[file]).check().diagnostics().to_vec()
}

fn accepts(body: &str) {
    let reports = diagnostics(body);
    assert!(reports.is_empty(), "{body}\n{reports:?}");
}

fn rejects(body: &str, code: &str, field: &str) {
    let reports = diagnostics(body);
    assert!(
        reports
            .iter()
            .any(|d| d.code.as_deref() == Some(code) && d.message.contains(field)),
        "{body}\nexpected {code} containing {field}\n{reports:?}"
    );
}

fn unreadable(body: &str, field: &str) {
    rejects(body, "E_MIDDLE_NOT_READABLE", field);
}

#[test]
fn observing_a_connected_view_never_changes_ordinary_read_or_drive_capabilities() {
    unreadable(
        "cell Top(clk:in Clock, rst:in Reset, up:in Flow<Bit>.sink) {
            up.ready := 1
            place Watch<Bit>(s:up)
            reg stolen:Bit reset(rst, up.ready)
            next stolen := 0
        }",
        "up.ready",
    );
    for drive in [
        "up.ready := 1",
        "place Accept<Bit>(s:up)",
        "inplace Accept<Bit>(s:up)",
        "let a = place Accept<Bit>(s:up)",
        "place Drive(y:up.ready)",
        "if true { up.ready := 1 }",
        "if false {} else { up.ready := 1 }",
        "if P { up.ready := 1 } else { place Accept<Bit>(s:up) }",
    ] {
        let top = |tail: &str| {
            format!(
                "cell Top<P:bool>(up:in Flow<Bit>.sink) {{ place Watch<Bit>(s:(up)) {drive} inplace Check<Bit>(up) {tail} }}"
            )
        };
        accepts(&top(""));
        unreadable(&top("signal copy:Bit := up.ready"), "up.ready");
    }
    accepts(
        r#"
        cell Top(x:in Bit) -> down:Flow<Bit>.source {
            let mid = place Send<Bit>(x:x)
            place Watch<Bit>(s:mid)
            mid.ready := down.ready
            down.valid := mid.valid
            down.payload := mid.payload
            place Watch<Bit>(s:down)
        }
    "#,
    );
    for suffix in [
        "signal copy:Bit := mid.ready",
        "let alias = mid",
        "place Bad(ready:mid.ready)",
    ] {
        unreadable(
            &format!(
                r#"
            cell Bad(ready:in Bit) {{}}
            cell Top(x:in Bit) {{
                let mid = place Send<Bit>(x:x)
                place Accept<Bit>(s:mid)
                place Watch<Bit>(s:mid)
                {suffix}
            }}
        "#
            ),
            "mid",
        );
    }
    rejects(
        "cell Broken(s:in Flow<Bit>.observe) { s.ready := 0 }",
        "E_MIDDLE_NOT_DRIVABLE",
        "s.ready",
    );
    rejects(
        "cell Broken(s:in Flow<Bit>.observe) { place Accept<Bit>(s:s) }",
        "E_MIDDLE_NOT_DRIVABLE",
        "s.ready",
    );
}

#[test]
fn observers_must_be_effect_only_syl_cells_with_visible_implementations() {
    for (decl, call) in [
        ("extern cell Bad(s:in Flow<Bit>.observe)", "place Bad(s:up)"),
        (
            "extern cell Leaf(x:in Bit) cell Bad(s:in Flow<Bit>.observe) { place Leaf(x:s.ready) }",
            "place Bad(s:up)",
        ),
        (
            "extern cell Leaf<T>(x:in T) cell Wrap<T>(x:in T) { place Leaf<T>(x:x) } cell Bad(s:in Flow<Bit>.observe) { inplace Wrap<Bit>(x:s.ready) }",
            "inplace Bad(s:up)",
        ),
        (
            "cell Bad(s:in Flow<Bit>.observe, y:out Bit) { y := s.ready }",
            "place Bad(s:up,y:result)",
        ),
        (
            "cell Bad(s:in Flow<Bit>.observe, y:inout Bit) { y := s.ready }",
            "place Bad(s:up,y:result)",
        ),
        (
            "cell Bad(s:in Flow<Bit>.observe) -> y:Bit { y := s.ready }",
            "let leak = place Bad(s:up)",
        ),
        (
            "cell Bad(s:in Flow<Bit>.observe, w:in Flow<Bit>.sink) { w.ready := s.ready }",
            "place Bad(s:up,w:other)",
        ),
        ("cell Bad(s:out Flow<Bit>.observe) {}", "place Bad(s:up)"),
    ] {
        unreadable(
            &format!(
                r#"
            {decl}
            cell Top(up:in Flow<Bit>.sink, other:in Flow<Bit>.sink) {{
                signal result:Bit
                up.ready := 1
                {call}
            }}
        "#
            ),
            "up.ready",
        );
    }
    // Externs retain normal access to already readable inputs.
    accepts(
        "extern cell Opaque(s:in Flow<Bit>.observe) cell Top(s:in Flow<Bit>.observe) { place Opaque(s:s) }",
    );
}

#[test]
fn map_receiver_and_regular_arguments_require_the_formals_readable_fields() {
    let maps = r#"
        map valid<T>(this s:Flow<T>.sink) -> Bit = s.valid
        map read<T>(s:Flow<T>.observe) -> Bit = s.ready
        map fire<T>(this s:Flow<T>.observe) -> Bit = s.ready and s.valid
    "#;
    accepts(&format!(
        r#"
        {maps}
        cell Top(up:in Flow<Bit>.sink, all:in Flow<Bit>.observe) {{
            up.ready := 1
            let mid = place Send<Bit>(x:up.valid)
            mid.ready := 1
            signal a:Bit := up.valid()
            signal b:Bit := mid.valid()
            signal c:Bit := all.fire()
            signal d:Bit := read<Bit>(s:all)
        }}
    "#
    ));
    for expr in ["read<Bit>(up)", "(up).fire()"] {
        unreadable(
            &format!(
                r#"
            {maps}
            cell Top(up:in Flow<Bit>.sink) {{
                up.ready := 1
                place Watch<Bit>(s:up)
                signal stolen:Bit := {expr}
            }}
        "#
            ),
            "up.ready",
        );
    }
    for expr in ["s.ready", "s.fire()", "read<T>(s)"] {
        unreadable(
            &format!("{maps} map leak<T>(this s:Flow<T>.sink) -> Bit = {expr}"),
            "s.ready",
        );
    }
}

#[test]
fn proofs_require_the_exact_connected_field_root_and_control_scope() {
    for drive in [
        "",
        "other.ready := 1",
        "if false { up.ready := 1 }",
        "if P { up.ready := 1 }",
        "if P { up.ready := 1 } else { other.ready := 1 }",
        "for i in 0..0 { up.ready := 1 }",
    ] {
        unreadable(
            &format!(
                "cell Top<P:bool>(up:in Flow<Bit>.sink, other:in Flow<Bit>.sink) {{ {drive} place Check<Bit>(s:up) }}"
            ),
            "up.ready",
        );
    }
    unreadable(
        "cell Top(down:out Flow<UInt<8>>.source) { down.valid := 1 down.payload[0] := 0 place Check<UInt<8>>(s:down) }",
        "down.payload",
    );
    let reports =
        diagnostics("cell Top(s:in Flow<Bit>.partial) { s.ready := 1 place Check<Bit>(s:s) }");
    assert!(
        reports.iter().any(|d| d.message.contains("payload")),
        "{reports:?}"
    );
}

#[test]
fn array_proofs_are_lexical_and_preserve_each_projected_endpoint() {
    for body in [
        "for i in 0..2 { up[i].ready := 1 place Watch<Bit>(s:(up[i])) }",
        "let taps = for i in 0..2 { place Accept<Bit>(s:up[i]) inplace Watch<Bit>(s:(up)[i]) }",
        "up.ready := zero() place ObserveAll<2,Bit>(s:up)",
        "up.ready := zero() place Check<Bit>(s:up[0])",
        "up[0].ready := 1 place Check<Bit>(s:up[0])",
    ] {
        accepts(&format!("cell Top(up:in [2] Flow<Bit>.sink) {{ {body} }}"));
    }
    for body in [
        "up[0].ready := 1 place Check<Bit>(s:up[1])",
        "up[0].ready := 1 place ObserveAll<2,Bit>(s:up)",
        "for i in 0..1 { up[i].ready := 1 for i in 1..2 { place Check<Bit>(s:up[i]) } }",
        "let taps = for i in 0..2 { up[0].ready := 1 place Check<Bit>(s:up[i]) }",
        "let taps = for i in 0..2 { signal stolen:Bit := up[i].ready place Check<Bit>(s:up[i]) }",
        "var i = 0 up[i].ready := 1 i = 1 place Check<Bit>(s:up[i])",
    ] {
        unreadable(
            &format!("cell Top(up:in [2] Flow<Bit>.sink) {{ {body} }}"),
            "ready",
        );
    }
    unreadable(
        "cell Top(up:in [2] Flow<Bit>.observe, secret:out Bit) { place Watch<Bit>(s:up[secret]) }",
        "secret",
    );
}

#[test]
fn observation_preserves_interface_identity_payload_and_array_shape() {
    for (ty, call) in [
        ("Flow<Bit>.sink", "place Check<UInt<1>>(s:up)"),
        ("Flow<Bit>.sink", "place Check<Bit>(s:up[0])"),
        ("Other<Bit>.sink", "place Check<Bit>(s:up)"),
        ("[2] Flow<Bit>.sink", "place ObserveAll<3,Bit>(s:up)"),
        ("[2] Flow<Bit>.sink", "place ObserveAll<2,UInt<1>>(s:up)"),
        ("[2] Flow<Bit>.sink", "place Check<Bit>(s:up)"),
    ] {
        rejects(
            &format!(
                r#"
            interface Other<T> {{ payload:T valid:Bit ready:Bit view sink {{ in payload in valid out ready }} }}
            cell Top(up:in {ty}) {{ up.ready := zero() {call} }}
        "#
            ),
            "E_MIDDLE_TYPE_MISMATCH",
            "Flow",
        );
    }
}
