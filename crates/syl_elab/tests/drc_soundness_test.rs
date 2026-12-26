use syl_elab::HardwareCompiler;
use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn check(source: &str, expected: Option<&str>) -> String {
    let ast = SourceParser::new(source).parse_file().expect(source);
    let hir = SemanticSession::new(&[ast]).resolve_hir().expect(source);
    let tir = hir.check_tir().expect(source);
    let result = HardwareCompiler::new().output_for_tir(&tir);
    let ds = result.diagnostics();
    if let Some(code) = expected {
        ds.iter()
            .find(|d| d.code.as_deref() == Some(code))
            .unwrap_or_else(|| panic!("{source}\n{ds:?}"))
            .message
            .clone()
    } else {
        assert!(ds.is_empty() && result.hwir().is_some(), "{source}\n{ds:?}");
        String::new()
    }
}

const LOOP: Option<&str> = Some("E_MIDDLE_COMBINATIONAL_CYCLE");
const CDC: Option<&str> = Some("E_MIDDLE_CDC_VIOLATION");

#[test]
fn local_and_nested_feedback_have_closed_paths() {
    assert!(check("cell T()->y:Bit {signal a:Bit a:=not a y:=a}", LOOP).contains("a -> a"));
    for op in ["place", "inplace"] {
        let ds = check(
            &format!(
                "cell Inv(x:in Bit)->y:Bit{{y:=not x}} cell Top()->z:Bit{{signal a:Bit let u_inv={op} Inv(x:a) a:=u_inv z:=a}}"
            ),
            LOOP,
        );
        if op == "place" {
            assert!(ds.contains("a -> u_inv.x -> u_inv.y"), "{ds}");
        }
    }
    check(
        "cell Delay(clk:in Clock,x:in Bit)->y:Bit{reg d:Bit next d:=x y:=d} cell Top(clk:in Clock)->y:Bit{signal a:Bit let q=place Delay(clk:clk,x:a) a:=not q y:=a}",
        None,
    );
}

#[test]
fn only_synchronous_memory_reads_break_address_feedback() {
    for (read, code) in [("a:=m[a]", LOOP), ("mem_read_sync(m,clk,1,a,a)", None)] {
        check(
            &format!(
                "cell T(clk:in Clock,d:in UInt<2>)->y:UInt<2>{{ mem m:[4]UInt<2> signal a:UInt<2> mem_write(m,clk,1,d,d) {read} y:=a }}"
            ),
            code,
        );
    }
}

#[test]
fn synchronizer_proof_covers_bypasses_and_undeclared_sinks() {
    for (dst, leak, code) in [
        ("src", "0", CDC),
        ("one", "0", CDC),
        ("two", "src", CDC),
        ("two", "one", CDC),
        ("two xor src", "0", CDC),
        ("two", "0", None),
    ] {
        check(
            &format!(
                "@cdc_sync(src,dst,clk) cell Bridge(clk:in Clock,src:in Bit,dst:out Bit,leak:out Bit){{ reg one:Bit reg two:Bit next one:=src next two:=one dst:={dst} leak:={leak} }}"
            ),
            code,
        );
    }
    check(
        "@cdc_sync(src,dst,cb) cell Bridge<A:Domain,B:Domain>(ca:in Clock<A>,ra:in Reset<A>,cb:in Clock<B>,src:in Bit)->dst:Bit{reg q:Bit reset(ra,0) reg r:Bit reset(ra,0) next q:=src next r:=q dst:=r}",
        CDC,
    );
}

#[test]
fn dual_clock_memory_requires_write_data_and_a_destination_sync_read() {
    for (read, code) in [
        ("mem_read_sync(m,cb,1,b,dst)", None),
        ("mem_read_sync(m,ca,1,b,dst)", CDC),
        ("dst:=m[b]", CDC),
    ] {
        check(
            &format!(
                "@cdc_sync(src,dst,cb) cell Bridge<A:Domain,B:Domain>(ca:in Clock<A>,cb:in Clock<B>,src:in UInt<8>,a:in UInt<2>,b:in UInt<2>)->dst:UInt<8>{{mem m:[4]UInt<8> mem_write(m,ca,1,a,src) {read}}}"
            ),
            code,
        );
    }
}

#[test]
fn reset_crossings_are_verified_at_the_declared_sink() {
    let sync = "@cdc_sync(src,dst,clk) cell ResetSync<D:Domain>(clk:in Clock<D>,src:in Bit)->dst:Reset<D> {reg one:Bit reg two:Bit next one:=src next two:=one dst:=two}";
    check(sync, None);
    check(&sync.replace("dst:=two", "dst:=one"), CDC);
    check(
        "cell T<A:Domain,B:Domain>(ca:in Clock<A>,rb:in Reset<B>)->y:Bit {reg q:Bit reset(rb,0) next q:=1 y:=q}",
        Some("E_MIDDLE_RESET_DOMAIN_MISMATCH"),
    );
}

#[test]
fn separate_destinations_each_require_their_own_clock() {
    let src="@cdc_sync(src,oa,ca) @cdc_sync(src,ob,cb)
        cell Bridge<A:Domain,B:Domain>(ca:in Clock<A>,ra:in Reset<A>,cb:in Clock<B>,rb:in Reset<B>,src:in Bit,oa:out Bit,ob:out Bit){
          reg a1:Bit reset(ra,0) reg a2:Bit reset(ra,0) next a1:=src next a2:=a1 oa:=a2
          reg b1:Bit reset(rb,0) reg b2:Bit reset(rb,0) next b1:=src next b2:=b1 ob:=b2
        }";
    check(src, None);
    check(&src.replace("ob:=b2", "ob:=b1"), CDC);
}
