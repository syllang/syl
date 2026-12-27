use syl_elab::HardwareCompiler;
use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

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
        let ast = SourceParser::new(&source).parse_file().unwrap();
        let hir = SemanticSession::new(&[ast]).resolve_hir().unwrap();
        let tir = hir.check_tir().unwrap();
        let result = HardwareCompiler::new().output_for_tir(&tir);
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
    let ast = SourceParser::new(source).parse_file().unwrap();
    let hir = SemanticSession::new(&[ast]).resolve_hir().unwrap();
    let tir = hir.check_tir().unwrap();
    let result = HardwareCompiler::new().output_for_tir(&tir);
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
        let ast = SourceParser::new(&source).parse_file().unwrap();
        let hir = SemanticSession::new(&[ast]).resolve_hir().unwrap();
        let tir = hir.check_tir().unwrap();
        let result = HardwareCompiler::new().output_for_tir(&tir);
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
