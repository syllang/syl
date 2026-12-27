use syl_elab::{ElaborationOutput, HardwareCompiler};
use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn compile(source: &str) -> ElaborationOutput {
    let ast = SourceParser::new(source).parse_file().expect(source);
    let hir = SemanticSession::new(&[ast]).resolve_hir().expect(source);
    let tir = hir.check_tir().expect(source);
    HardwareCompiler::new().output_for_tir(&tir)
}

#[test]
fn placed_inout_pins_must_share_a_fixed_net() {
    for (actual, rejected) in [
        ("q[0][1]", false),
        ("q[i][1]", true),
        ("q[1][i]", true),
        ("q[i][j]", true),
        ("q[i eq j][0]", true),
    ] {
        let source = format!(
            "cell Pin(io:inout Bit, data:in Bit) {{ io := data }}
             cell Top(q:inout [2]UInt<2>, i:in Bit, j:in Bit) {{
                 place Pin(io:{actual},data:j)
             }}"
        );
        let result = compile(&source);
        let ds = result.diagnostics();
        if rejected {
            assert!(result.hwir().is_none(), "{source}");
            assert_eq!(ds.len(), 1, "{source}\n{ds:?}");
            assert_eq!(
                ds[0].code.as_deref(),
                Some("E_MIDDLE_DYNAMIC_INOUT_CONNECTION")
            );
            assert!(ds[0].message.contains("Pin.io"), "{ds:?}");
            let span = ds[0].span;
            assert!(source[span.start..span.end].contains(actual), "{ds:?}");
        } else {
            assert!(ds.is_empty() && result.hwir().is_some(), "{source}\n{ds:?}");
        }
    }
}

#[test]
fn a_generate_index_is_static_for_every_pin_instance() {
    let source = "cell Pin(io:inout Bit, data:in Bit) { io := data }
        cell Top<N:nat=2>(q:inout [N]Bit, d:in Bit) {
            for i in 0..N { place Pin(io:q[i],data:d) }
        }";
    let result = compile(source);
    assert!(result.hwir().is_some(), "{:?}", result.diagnostics());
}

#[test]
fn decode_cost_counts_only_runtime_dimensions() {
    for (target, rejected) in [
        ("q[0][0]", false),
        ("q[i][0]", false),
        ("q[0][j]", false),
        ("q[i][j]", true),
    ] {
        let source = format!(
            "cell Top(q:inout [128]UInt<64>, i:in UInt<7>, j:in UInt<6>) {{ {target} := 0 }}"
        );
        let result = compile(&source);
        let ds = result.diagnostics();
        if rejected {
            assert!(result.hwir().is_none());
            assert_eq!(ds.len(), 1, "{source}\n{ds:?}");
            assert_eq!(ds[0].code.as_deref(), Some("E_MIDDLE_INOUT_DECODE_LIMIT"));
            assert!(ds[0].message.contains("8192"), "{ds:?}");
        } else {
            assert!(ds.is_empty() && result.hwir().is_some(), "{source}\n{ds:?}");
        }
    }
}

#[test]
fn dynamic_drives_need_the_enable_at_the_selected_pin() {
    for (body, rejected) in [
        (
            "signal pin:Bit := select { en => d, default => z<Bit>() } q[i] := pin",
            true,
        ),
        (
            "signal pin:[2]Bit pin[0] := d pin[1] := select {en => d, default => z<Bit>()} q[i] := pin[0]",
            false,
        ),
        (
            "signal pin:[2]Bit pin[0] := d pin[1] := select {en => d, default => z<Bit>()} q[i] := pin[1]",
            true,
        ),
        ("place Gate(p:q[i],d:d,en:en)", true),
        (
            "place Pass(p:q[i],v:select { en => d, default => z<Bit>() },other:d)",
            true,
        ),
        (
            "signal pin:Bit := select { en => d, default => z<Bit>() } place Pass(p:q[i],v:pin,other:d)",
            true,
        ),
        (
            "signal pin:Bit := select { en => d, default => z<Bit>() } place Pass(p:q[i],v:d,other:pin)",
            false,
        ),
        ("place Wrap(p:q[i],d:d,en:en)", true),
        (
            "signal pin:Bit place Gate(p:pin,d:d,en:en) q[i] := pin",
            true,
        ),
        ("inplace Gate(p:q[i],d:d,en:en)", false),
        (
            "let pin:Bit = select { en => d, default => z<Bit>() } q[i] := pin",
            false,
        ),
        ("place Gate(p:q[0],d:d,en:en)", false),
        (
            "signal pin:Bit := d q[i] := select { en => pin, default => z<Bit>() }",
            false,
        ),
    ] {
        let source = format!(
            "cell Pass(p:out Bit,v:in Bit,other:in Bit) {{ p := v }}
             cell Gate(p:out Bit,d:in Bit,en:in Bit) {{ p := select {{ en => d, default => z<Bit>() }} }}
             cell Wrap(p:out Bit,d:in Bit,en:in Bit) {{ place Gate(p:p,d:d,en:en) }}
             cell Top(q:inout [2]Bit,i:in Bit,d:in Bit,en:in Bit) {{ {body} }}"
        );
        let result = compile(&source);
        let ds = result.diagnostics();
        if rejected {
            assert!(result.hwir().is_none(), "{source}");
            assert_eq!(ds.len(), 1, "{source}\n{ds:?}");
            assert_eq!(ds[0].code.as_deref(), Some("E_MIDDLE_HIDDEN_INOUT_ENABLE"));
            let span = ds[0].span;
            assert!(
                source[span.start..span.end].contains("q[i]"),
                "{source}\n{ds:?}"
            );
            assert!(
                source[span.start..span.end].contains("z<Bit>()")
                    || ds[0]
                        .related
                        .iter()
                        .any(|r| source[r.span.start..r.span.end].contains("z<Bit>()")),
                "{source}\n{ds:?}"
            );
        } else {
            assert!(ds.is_empty() && result.hwir().is_some(), "{source}\n{ds:?}");
        }
    }
}
