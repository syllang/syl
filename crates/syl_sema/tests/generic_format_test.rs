use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn diagnostics(source: &str) -> Vec<syl_span::Diagnostic> {
    let file = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[file]).check().diagnostics().to_vec()
}

fn format_error(source: &str, capture: &str) -> String {
    let reports = diagnostics(source);
    let error = reports
        .iter()
        .find(|d| d.code.as_deref() == Some("E_MIDDLE_FORMAT"))
        .unwrap_or_else(|| panic!("{source}\n{reports:?}"));
    assert_eq!(&source[error.span.start..error.span.end], capture);
    error.message.clone()
}

#[test]
fn numeric_formats_check_each_concrete_payload_after_forwarding() {
    let declarations = r#"
        enum State { Idle, Busy, Done }
        struct Config { width: nat }
        bundle Empty {}
        bundle Packet<T> { valid: Bit, data: T }
        interface Stream<T> { data: T view tap { in data } }
        cell Watch<T>(clk: in Clock, word: in T) {
            log("sample {word:#x} {word:#X} {word:09b} {word:d} {word:s} {word:u}")
            assert(clk:clk, zero<Bit>(), "value={0:#06x}", word)
        }
        cell Relay<Q>(clk: in Clock, x: in Q) { place Watch<Q>(clk:clk, word:x) }
    "#;
    let source = |ty: &str| {
        format!(
            r#"
        {declarations}
        cell Top(clk:in Clock, x:in {ty}) {{
            place Relay<Bit>(clk:clk, x:zero<Bit>())
            inplace Relay<{ty}>(clk:clk, x:x)
        }}
    "#
        )
    };
    for ty in [
        "Bit",
        "UInt<8>",
        "Bits<65>",
        "SInt<11>",
        "State",
        "Packet<Packet<UInt<7>>>",
    ] {
        let reports = diagnostics(&source(ty));
        assert!(reports.is_empty(), "{ty} {reports:?}");
    }
    for ty in [
        "Clock",
        "Reset",
        "Config",
        "Empty",
        "Stream<Bit>",
        "Stream<Bit>.tap",
        "[2] Bit",
        "Packet<Config>",
        "Packet<Clock>",
        "Packet<[2] UInt<8>>",
    ] {
        assert!(
            format_error(&source(ty), "word").contains("cannot format"),
            "{ty}"
        );
    }
    // Invalid widths are rejected at the declaration before specialization.
    let reports = diagnostics(&source("UInt<0>"));
    assert!(
        reports.iter().any(|d| {
            d.code.as_deref() == Some("E_MIDDLE_TYPE_MISMATCH")
                && d.message.contains("positive natural bit width")
        }),
        "{reports:?}"
    );
}

#[test]
fn open_payloads_require_explicit_representation_even_inside_bundles() {
    for statement in [
        r#"log("{data}")"#,
        r#"log("{data:?}")"#,
        r#"assert(ok, "{}", data)"#,
        r#"assert(ok, "{0:#x} {0:?}", data)"#,
    ] {
        for ty in ["T", "Packet<T>"] {
            let source = format!(
                "bundle Packet<P> {{ field:P }} cell Watch<T>(clk:in Clock, ok:in Bit, data:in {ty}) {{ {statement} }}"
            );
            let message = format_error(&source, "data");
            assert!(message.contains("explicit bit format"), "{message}");
        }
    }
    for kind in ["Domain", "bool", "nat"] {
        let source =
            format!("cell Watch<D:{kind}>(clk:in Clock, data:in D) {{ log(\"{{data:#x}}\") }}");
        assert!(format_error(&source, "data").contains("cannot format"));
    }
}

#[test]
fn checking_specialized_formats_preserves_software_values_and_read_capabilities() {
    let source = r#"
        struct Config { enabled: bool, limit: nat }
        cell Watch<T>(clk:in Clock, word:in T) {
            var cfg = Config { enabled:true, limit:4 }
            log("{cfg} {cfg.limit} {word:#b}")
        }
        cell Top(clk:in Clock, word:in UInt<9>) {
            place Watch<UInt<9>>(clk:clk, word:word)
        }
    "#;
    assert!(diagnostics(source).is_empty());
    for statement in [r#"log("{word:#x}")"#, r#"assert(ok, "{:b}", word)"#] {
        let source = format!("cell Bad<T>(clk:in Clock, ok:in Bit, word:out T) {{ {statement} }}");
        let reports = diagnostics(&source);
        assert!(
            reports
                .iter()
                .any(|d| d.code.as_deref() == Some("E_MIDDLE_NOT_READABLE")),
            "{reports:?}"
        );
    }
}
