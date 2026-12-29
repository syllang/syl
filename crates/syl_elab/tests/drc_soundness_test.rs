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
fn read_and_drive_offsets_share_the_whole_signal_origin() {
    let source = r#"
        bundle Packet { flag:Bit, data:UInt<3> }
        cell Top(x:in UInt<3>, i:in Bit, y:out UInt<3>, z:out UInt<3>) {
            signal a:[2]Packet
            a[0].flag:=0 a[1].flag:=1
            a[0].data:=x
            a[1].data:=a[0].data
            y:=a[1].data
            z:=a[i].data
        }
    "#;
    check(source, None);
    check(
        &source.replace("i:in Bit", "i:in UInt<2>"),
        Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"),
    );
    check(
        &source.replace("a[1].data:=a[0].data", "a[1].data:=a[i].data"),
        LOOP,
    );
}

#[test]
fn dynamic_indices_select_one_element_at_each_dimension() {
    const OUTSIDE: Option<&str> = Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS");
    for (expression, expected) in [
        ("a[row][col][bit]", None),
        ("a[row][1][3]", None),
        ("a[wide][col][bit]", OUTSIDE),
        ("a[row][wide][bit]", OUTSIDE),
        ("a[row][2][bit]", OUTSIDE),
        ("a[row][col][4]", OUTSIDE),
        ("a[row][col][wide]", OUTSIDE),
        ("word[bit]", None),
        ("word[wide]", OUTSIDE),
        ("word[4]", OUTSIDE),
        ("b[row][col]", None),
        ("b[row][bit]", OUTSIDE),
        ("b[row][2]", OUTSIDE),
    ] {
        check(
            &format!(
                "cell Top(a:in [2][2]UInt<4>, b:in [2][2]Bit, row:in Bit, col:in Bit,
                          bit:in UInt<2>, wide:in UInt<3>, y:out Bit) {{
                     let word = a[row][col]
                     y := {expression}
                 }}"
            ),
            expected,
        );
    }
}

#[test]
fn selected_place_reads_include_each_branch_guard_and_selector() {
    let source = |body: &str| {
        format!(
            "cell Top(a:in [2]UInt<4>,b:in [2]UInt<4>,s:in Bit,i:in Bit,y:out UInt<4>) {{
                     signal q:[2]UInt<4>
                     q[0]:=a[0]
                     {body}
                 }}"
        )
    };
    for expr in [
        "(select{s=>q,default=>b})[1]",
        "(select{s=>b,default=>q})[1]",
        "(select{s=>a,default=>select{i=>q,default=>b}})[1]",
        "(select{q[1][0]=>a,default=>b})[i]",
        "(select{s=>a,default=>b})[q[1][0]]",
    ] {
        check(
            &source(&format!("y:={expr}")),
            Some("E_MIDDLE_UNDRIVEN_READ"),
        );
    }
    // Reading the lower lane to drive the upper lane is acyclic.
    for (index, result) in [(0, None), (1, LOOP)] {
        check(
            &source(&format!(
                "let r=select{{s=>q,default=>b}} q[1]:=r[{index}] y:=q[1]"
            )),
            result,
        );
    }
}

#[test]
fn selected_arrays_use_the_normal_bounds_proof_in_a_generated_instance() {
    check(
        "cell Copy(x:in UInt<4>,y:out UInt<4>){y:=x}
         cell Top<N:nat>(a:in [N]UInt<4>,b:in [N]UInt<4>,s:in Bit,y:out [N]UInt<4>){
             let copies=for p in 0..N {
                 place Copy(x:(select{s=>a, default=>b})[p], y:y[p])
             }
         }",
        None,
    );
}

#[test]
fn memory_index_width_is_scoped_to_the_declaration_being_read() {
    for (width, result) in [(2, None), (3, Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"))] {
        check(
            &format!(
                "cell Top<P:bool>(a:in UInt<4>,b:in UInt<4>,s:in Bit,i:in Bit,y:out Bit) {{
            if P {{
                signal addresses:UInt<4> := a
                y := (select{{s=>a,default=>b}})[addresses[i]]
            }} else {{
                mem addresses:[2]UInt<{width}>
                y := (select{{s=>a,default=>b}})[addresses[i]]
            }}
        }}"
            ),
            result,
        );
    }
}

#[test]
fn computed_select_arms_use_the_type_of_the_index() {
    for (index, valid) in [
        ("a[0]", true),
        ("a[1:0]", true),
        ("i == s", true),
        ("j >> 1", true),
        ("j", false),
        ("4", false),
        ("a[2:0]", false),
    ] {
        check(
            &format!(
                "cell Top(a:in UInt<4>, b:in UInt<4>, s:in Bit,i:in Bit,j:in UInt<3>,y:out Bit) {{
                         y:=(select{{s=>a+b,default=>a-b}})[{index}]
                     }}"
            ),
            (!valid).then_some("E_MIDDLE_TYPE_MISMATCH"),
        );
    }
}

#[test]
fn a_drive_on_another_lane_or_another_branch_does_not_cover_a_read() {
    for body in [
        "s[0]:=x y:=s[1]",
        "s[0]:=x y:=s[i]",
        "s[0]:=x if P { s[1]:=x y:=x } else { y:=s[1] }",
        "s[0]:=x if P { s[1]:=x } y:=s[1]",
    ] {
        for ty in ["Bit", "UInt<5>"] {
            check(
                &format!(
                    "cell Top<P:bool>(x:in {ty}, i:in Bit, y:out {ty}) {{ signal s:[2] {ty} {body} }}"
                ),
                Some("E_MIDDLE_UNDRIVEN_READ"),
            );
        }
    }
}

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

#[test]
fn bidirectional_ports_have_independent_read_and_drive_paths() {
    check(
        "cell C(p:inout Bit,x:in Bit){p:=not x} cell T()->z:Bit{signal a:Bit place C(a,a) z:=a}",
        LOOP,
    );
    check(
        "cell C(p:inout Bit,x:in Bit){p:=z()} cell T()->z:Bit{signal a:Bit place C(a,a) z:=a}",
        None,
    );
    check(
        "cell C(p:inout Bit)->y:Bit{y:=not p} cell T()->z:Bit{signal a:Bit let b=place C(a) a:=b z:=a}",
        LOOP,
    );
    for (driver, expected) in [("i", CDC), ("a", CDC), ("b", None), ("z()", None)] {
        check(
            &format!(
                "@cdc_sync(i,o,c) cell T(i:in Bit,o:out Bit,c:in Clock,p:inout Bit){{reg a:Bit reg b:Bit next a:=i next b:=a o:=b p:={driver}}}"
            ),
            expected,
        );
    }
}

#[test]
fn hierarchical_synchronizers_count_the_shortest_destination_path() {
    let flop = "cell D(c:in Clock,x:in Bit)->y:Bit{reg q:Bit next q:=x y:=q}";
    for (out, leak, code) in [("b", "a", CDC), ("b xor a", "0", CDC), ("b", "0", None)] {
        let bridge = format!(
            "@cdc_sync(i,o,c) cell S(c:in Clock,i:in Bit,o:out Bit,leak:out Bit){{let a=place D(c,i) let b=place D(c,a) o:={out} leak:={leak}}}"
        );
        check(&format!("{flop} {bridge}"), code);
    }
    for (out, leak) in [("b", "d"), ("b xor d", "0")] {
        check(
            &format!(
                "{flop} @cdc_sync(i,o,c) cell S(c:in Clock,i:in Bit,o:out Bit,leak:out Bit){{reg a:Bit reg b:Bit next a:=i next b:=a let d=place D(c,i) o:={out} leak:={leak}}}"
            ),
            CDC,
        );
    }
    check(
        &format!(
            "{flop} @cdc_sync(i,o,c) cell S(c:in Clock,k:in Clock,i:in Bit)->o:Bit{{let a=place D(k,i) let b=place D(c,a) o:=b}}"
        ),
        CDC,
    );
    check(&format!("{flop}
        cell Wrapper(c:in Clock,x:in Bit)->y:Bit{{let q=place D(c,x) y:=q}}
        @cdc_sync(i,o,c) cell S(c:in Clock,i:in Bit)->o:Bit{{let a=place Wrapper(c,i) let b=place D(c,a) o:=b}}
        cell Top(a:in Clock,b:in Clock,x:in Bit)->y:Bit{{let q=place D(a,x) let s=place S(b,q) y:=s}}"),None);
}

#[test]
fn reset_bridges_require_a_constant_inactive_input_and_full_release_chain() {
    for (polarity, active, inactive, output) in [
        ("ActiveHigh", 1, 0, "Reset<D>"),
        ("ActiveLow", 1, 0, "Reset<D>"),
        ("ActiveLow", 0, 1, "Reset<D,Sync,ActiveLow>"),
        ("ActiveLow", 0, 1, "Reset<D,Async,ActiveLow>"),
    ] {
        for (first, second, result, code) in [
            (inactive, "s1", "s2", None),
            (active, "s1", "s2", CDC),
            (inactive, "s1", "s1", CDC),
            (inactive, "0", "s2", CDC),
        ] {
            check(&format!("@cdc_sync(r,o,c) cell Bridge<D:Domain>(c:in Clock<D>,r:in Reset<D,Async,{polarity}>)->o:{output}{{
                reg s1:Bit reset(r,{active}) reg s2:Bit reset(r,{active})
                next s1:={first} next s2:={second} o:={result} }}"),code);
        }
    }
}

#[test]
fn bit_projection_survives_aliases_fields_and_instances() {
    for (field, code) in [("x", None), ("y", LOOP)] {
        check(
            &format!(
                "bundle B{{x:Bit y:Bit}} cell T(i:in Bit)->o:Bit{{signal b:B b.x:=i b.y:=b.{field} o:=b.y}}"
            ),
            code,
        );
    }
    for (alias, rhs) in [
        ("signal w:UInt<2>:=v", "w"),
        ("let w=place Id(v)", "w"),
        ("", "(not v)"),
    ] {
        for (bit, code) in [(0, None), (1, LOOP)] {
            check(
                &format!(
                    "cell Id(x:in UInt<2>)->z:UInt<2>{{z:=x}} cell T(i:in Bit)->y:UInt<2>{{signal v:UInt<2> v[0]:=i {alias} v[1]:={rhs}[{bit}] y:=v}}"
                ),
                code,
            );
        }
    }
}

#[test]
fn mutually_exclusive_generate_branches_cannot_complete_a_cycle() {
    for (source, code) in [("i", None), ("b", LOOP)] {
        check(
            &format!(
                "cell T<C:bool>(i:in Bit)->y:Bit{{signal a:Bit signal b:Bit if C {{a:={source} b:=a}} else {{b:=i a:=b}} y:=a}}"
            ),
            code,
        );
    }
}

#[test]
fn constant_indices_distinguish_symbolic_width_array_words() {
    let valid =
        "cell T<W:nat>(i:in UInt<W>)->z:[2]UInt<W>{signal y:[2]UInt<W> y[0]:=i y[1]:=y[0] z:=y}";
    check(valid, None);
    check(&valid.replace(":=y[0]", ":=y[1]"), LOOP);
    check(
        &valid.replace("y[1]:=y[0]", ""),
        Some("E_MIDDLE_UNDRIVEN_SIGNAL"),
    );
    check(
        &valid.replace("y[1]:=", "y[2]:="),
        Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"),
    );
}

#[test]
fn only_validated_release_stages_may_use_a_foreign_async_reset() {
    let bridge="@cdc_sync(r,o,c) cell Bridge<A:Domain,B:Domain>(c:in Clock<B>,r:in Reset<A,Async,ActiveHigh>)->o:Reset<B>{
        reg s1:Bit reset(r,1) reg s2:Bit reset(r,1) next s1:=0 next s2:=s1 o:=s2 }";
    check(bridge, None);
    check(&bridge.replace("o:=s2", "o:=s1"), CDC);
    check(
        &bridge.replace("o:=s2", "reg extra:Bit reset(r,1) next extra:=0 o:=s2"),
        CDC,
    );
    check(
        &bridge.replace("Async", "Sync"),
        Some("E_MIDDLE_RESET_DOMAIN_MISMATCH"),
    );
}

#[test]
fn shifts_casts_and_part_selects_keep_static_bit_dependencies() {
    for (source, code) in [
        ("(v >> 1)[0]", None),
        ("(v >>> 1)[0]", None),
        ("(v >>> 0)[0]", LOOP),
        ("zext<4>(v)[2]", None),
        ("sext<4>(v)[3]", None),
        ("truncate<1>(v)[0]", LOOP),
        ("resize<4>(v)[0]", LOOP),
        ("unpack<UInt<2>>(pack(v))[1]", None),
        ("v[1 +: 1][0]", None),
        ("v[0 +: 1][0]", LOOP),
        ("v[as_uint(v[0]) +: 1][0]", LOOP),
        ("v != 0", LOOP),
        ("(v >> v)[0]", LOOP),
    ] {
        check(
            &format!(
                "cell Top(i:in Bit)->q:UInt<2>{{signal v:UInt<2> v[1]:=i v[0]:={source} q:=v}}"
            ),
            code,
        );
    }
}

#[test]
fn masked_ram_crossing_cannot_use_the_async_payload_as_a_lane_enable() {
    for (mask, code) in [("lanes", None), ("as_bits(src)", CDC)] {
        check(&format!("@cdc_sync(src,dst,cb) cell Bridge<A:Domain,B:Domain>(ca:in Clock<A>,cb:in Clock<B>,src:in UInt<8>,lanes:in Bits<8>,a:in UInt<2>,b:in UInt<2>)->dst:UInt<8>{{
        mem m:[4]UInt<8> mem_write_masked(m,ca,1,{mask},a,src) mem_read_sync(m,cb,1,b,dst)}}"),code);
    }
}

#[test]
fn generated_signals_need_complete_drives_within_their_declaration() {
    let undriven = Some("E_MIDDLE_UNDRIVEN_SIGNAL");
    let source = |body: &str| {
        format!(
            "cell T<USE:bool,SUB:bool,W:nat>(i:in Bit,d:in UInt<W>) -> y:Bit {{
             if USE {{ {body} y := i }} else {{ y := 0 }}
         }}"
        )
    };
    for valid in [
        "signal p:Bit:=i",
        "signal p:UInt<W>:=d",
        "signal p:UInt<2> p[0]:=i p[1]:=0",
        "signal p:[2]UInt<W> p[0]:=d p[1]:=d",
        "signal p:Bit if SUB {p:=i} else {p:=0}",
    ] {
        check(&source(valid), None);
    }
    for partial in [
        "signal p:Bit",
        "signal p:UInt<W> if SUB {p:=d}",
        "signal p:UInt<2> p[1]:=i",
        "signal p:[2]UInt<W> p[0]:=d",
        "signal p:Bit if SUB {p:=i}",
    ] {
        check(&source(partial), undriven);
    }
    check(
        "cell T<A:bool>(i:in Bit){ signal p:Bit if A {p:=i} }",
        undriven,
    );
}

#[test]
fn generate_shadows_and_adjacent_bits_cannot_supply_missing_drivers() {
    let undriven = Some("E_MIDDLE_UNDRIVEN_SIGNAL");
    check(
        "cell T<A:bool>(i:in Bit){ signal p:Bit:=i if A {signal p:Bit} }",
        undriven,
    );
    check(
        "cell T<A:bool>(i:in Bit){ signal p:Bit if A {signal p:Bit:=i} else {p:=i} }",
        undriven,
    );
    let partial = "cell T<A:bool>(i:in Bit)->y:Bit {
        if A { signal p:UInt<2> p[0]:=i y:=p[1] } else { y:=0 }
    }";
    check(partial, Some("E_MIDDLE_UNDRIVEN_READ"));
    check(&partial.replace("p[0]:=i", "p[0]:=0 p[1]:=i"), None);
}

#[test]
fn generated_declarations_have_distinct_widths_and_drivers() {
    for branches in [
        "if A { WIDE } else { signal p:Bit:=i }",
        "if A { signal p:Bit:=i } else { WIDE }",
        "signal p:Bit:=i if A { WIDE }",
    ] {
        let src = |extra: &str| {
            format!(
                "cell T<A:bool>(i:in Bit){{ {} }}",
                branches.replace("WIDE", &format!("signal p:UInt<2> p[0]:=i {extra}"))
            )
        };
        check(&src(""), Some("E_MIDDLE_UNDRIVEN_SIGNAL"));
        check(&src("p[1]:=i"), None);
        check(&src("p[2]:=i"), Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"));
    }
    check(
        "cell T<A:bool>(i:in Bit){signal p:Bit:=i if A {signal p:Bit:=i}}",
        None,
    );
}

#[test]
fn generated_next_keeps_branch_local_register_reads_in_scope() {
    check(
        "cell T<A:bool>(clk:in Clock,x:in Bit)->y:Bit {
             reg holder:Bit
             if A { reg stage:Bit next stage:=x next holder:=stage } else { next holder:=x }
             y:=holder
        }",
        None,
    );
}

#[test]
fn conditional_and_direct_next_updates_share_one_driver() {
    let source = |updates: &str| {
        format!("cell T<A:bool>(clk:in Clock,i:in Bit)->o:Bit{{reg q:Bit {updates} o:=q}}")
    };
    for updates in [
        "next q:=i next q:=not i",
        "next q:=i if A { next q:=not i }",
        "if A {next q:=i} if A {next q:=not i}",
    ] {
        check(&source(updates), Some("E_MIDDLE_DUPLICATE_NEXT_DRIVER"));
    }
    check(&source("if A {next q:=i} else {next q:=not i}"), None);
    check(&source("if A {next q:=i}"), None);
}

#[test]
fn crossing_net_names_reserve_declarations_in_descendant_branches() {
    for suffix in 0..3 {
        for condition in ["B", "true"] {
            let p = format!("syl_next_holder_{suffix}");
            let source = format!(
                "cell S<A:bool,B:bool>(clk:in Clock,i:in Bit,y:out Bit) {{
                reg holder: Bit
                if A {{
                    if {condition} {{signal {p}: Bit := i next holder := {p}}}
                    else {{next holder := not i}}
                }} else {{next holder := not i}}
                y := holder
            }}"
            );
            check(&source, None);
        }
    }
}

#[test]
fn bounds_use_the_index_declaration_visible_at_the_access() {
    for (target, expected) in [
        ("wide", None),
        ("narrow", Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS")),
    ] {
        check(&format!("cell T<A:bool>(narrow:in UInt<2>,wide:in UInt<4>,i:in UInt<1>,j:in UInt<2>,y:out Bit) {{
            if A {{signal idx:UInt<1> := i y:=narrow[idx]}}
            else {{signal idx:UInt<2> := j y:={target}[idx]}}
        }}"), expected);
    }
}

#[test]
fn a_sized_high_impedance_alias_preserves_the_tristate_enable() {
    let source = r#"
        cell Top(a:in UInt<3>, b:in UInt<3>, en:in Bit, p:inout UInt<3>) {
            let off:UInt<3> = z()
            p := select { en => a, default => off }
            p := select { not en => b, default => off }
        }
    "#;
    check(source, None);
    for overlap in [
        source.replace("not en", "en"),
        source.replace("z()", "zero()"),
    ] {
        check(&overlap, Some("E_MIDDLE_DUPLICATE_HARDWARE_DRIVER"));
    }
}
