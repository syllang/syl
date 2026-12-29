use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn diagnostics(source: &str) -> Vec<syl_span::Diagnostic> {
    let ast = SourceParser::new(source).parse_file().expect(source);
    SemanticSession::new(&[ast]).check().diagnostics().to_vec()
}

fn rejects(source: &str, code: &str) {
    let ds = diagnostics(source);
    assert!(
        ds.iter().any(|d| d.code.as_deref() == Some(code)),
        "{source}\n{ds:?}"
    );
}
fn accepts(source: &str) {
    let ds = diagnostics(source);
    assert!(ds.is_empty(), "{source}\n{ds:?}");
}
const MISMATCH: &str = "E_MIDDLE_TYPE_MISMATCH";

#[test]
fn generic_defaults_reject_division_and_remainder_by_known_zero() {
    const INVALID: &str = "E_MIDDLE_INVALID_CONST_BINARY";
    let source = "cell G<N:nat=1/0,W:nat=2%0>(){}";
    let spans = diagnostics(source)
        .into_iter()
        .filter(|d| d.code.as_deref() == Some(INVALID))
        .map(|d| d.span.start)
        .collect::<Vec<_>>();
    assert_eq!(
        spans,
        [source.find('0').unwrap(), source.rfind('0').unwrap()]
    );
    for source in [
        "cell G<W:nat=pow2(7)/0>(x:in UInt<W>)->y:UInt<W>{y:=x}",
        "cell G<W:nat=9 % (2 - 2)>(){}",
        "cell G<W:nat=max(1,pow2(7)/(4-4))>(){}",
        "const ZERO:nat=0 cell G<W:nat=10 / ZERO>(){}",
        "fn f()->nat{0} cell G<W:nat=pow2(7)/f()>(){}",
        "cell G<N:nat,W:nat=N/0>(){}",
        "cell G<N:nat=0,W:nat=16/N>(){}",
        "cell G<N:nat,W:nat=16/N>(){} cell Top(){place G<0>()}",
        "cell G<N:nat=0,W:nat=match N{0=>16/N,_=>1,}>(){}",
        "cell G<W:nat=select priority{1=>16/0,default=>1,}>(){}",
        "cell G<W:nat=select priority{(false || ((1/0) eq 0))=>16,default=>1,}>(){}",
    ] {
        rejects(source, INVALID);
    }
    for source in [
        "cell G<N:nat,W:nat=16/N>(){}",
        "cell G<N:nat,W:nat=16/N>(){} cell Top(){place G<4>()}",
        "cell G<N:nat,W:nat=16/N>(){} cell Top(){place G<0,8>()}",
        "cell G<N:nat,W:nat=16/N>(){} cell Top<X:nat>(){place G<0,X>()}",
        "cell G<N:nat=0,W:nat=select priority{N eq 0=>1,default=>16/N,}>(){}",
        "cell G<N:nat=0,W:nat=match N{0=>1,_=>16/N,}>(){}",
        "cell G<W:nat=select priority{(true || ((1/0) eq 0))=>16,default=>1,}>(){}",
        "cell G<W:nat=select priority{(false && ((1%0) eq 0))=>16,default=>1,}>(){}",
    ] {
        accepts(source);
    }
}

#[test]
fn drivers_registers_and_callers_require_identical_types() {
    for (a, b) in [
        ("UInt<4>", "UInt<8>"),
        ("UInt<8>", "UInt<4>"),
        ("Bit", "UInt<1>"),
        ("Bits<8>", "UInt<8>"),
        ("SInt<8>", "UInt<8>"),
    ] {
        for body in [
            "y:=x",
            "signal v:B:=x y:=v",
            "reg q:B next q:=x y:=q",
            "y:=select {1=>x,default=>0}",
        ] {
            rejects(
                &format!(
                    "cell Top(clk:in Clock,x:in {a})->y:{b} {{ {} }}",
                    body.replace('B', b)
                ),
                MISMATCH,
            );
        }
    }
    for op in ["place", "inplace"] {
        rejects(
            &format!(
                "cell Pass<T>(x:in T)->y:T {{y:=x}} bundle Beat {{a:Bit}} cell T(x:in Beat)->y:UInt<5> {{let r={op} Pass<UInt<5>>(x:x) y:=r}}"
            ),
            MISMATCH,
        );
        rejects(
            &format!(
                "cell Pass<W:nat>(x:in UInt<W>)->y:UInt<W> {{y:=x}} cell T(x:in UInt<8>)->y:UInt<4> {{let r={op} Pass<8>(x:x) y:=r}}"
            ),
            MISMATCH,
        );
    }
    for arg in ["a", "x:a"] {
        rejects(
            &format!(
                "map id<W:nat>(x:UInt<W>)->UInt<W> = x cell T(a:in UInt<4>)->y:UInt<8> {{y:=id<8>({arg})}}"
            ),
            MISMATCH,
        );
    }
    rejects(
        "cell T(x:in UInt<4>,a:in UInt<8>)->y:UInt<8>{y:=a+x}",
        MISMATCH,
    );
}

#[test]
fn interface_payload_matches_across_views() {
    let src = "interface Stream<T>{ payload:T ready:Bit view source {out payload in ready} view sink {in payload out ready} }
    cell Sink<T>(s:in Stream<T>.sink){s.ready:=1}
    cell Top(s:in Stream<UInt<4>>.sink){place Sink<UInt<8>>(s:s)}";
    rejects(src, MISMATCH);
    accepts(&src.replace("UInt<8>", "UInt<4>"));
}

#[test]
fn integer_literals_respect_signed_and_unsigned_bounds() {
    for (ty, lo, hi) in [
        ("Bit", 0, 1),
        ("Bits<3>", 0, 7),
        ("UInt<8>", 0, 255),
        ("SInt<8>", -128, 127),
    ] {
        let design = |v: i32| format!("cell Top()->y:{ty} {{y:={v}}}");
        accepts(&design(lo));
        accepts(&design(hi));
        for n in [lo - 1, hi + 1] {
            rejects(&design(n), "E_MIDDLE_LITERAL_OUT_OF_RANGE");
        }
    }
    for src in [
        "cell T(clk:in Clock){reg q:Bit next q:=2}",
        "map bad()->UInt<2> = 4",
        "const K:nat=256 cell T()->y:UInt<8>{y:=K}",
        "cell T()->y:Bit{y:=match 0 {0=>0,_=>2}}",
    ] {
        rejects(src, "E_MIDDLE_LITERAL_OUT_OF_RANGE");
    }
}

#[test]
fn generic_values_and_types_have_disjoint_kinds() {
    for kind in ["nat", "bool", "Domain"] {
        for ty in ["Beat", "State", "Bit", "UInt<4>"] {
            rejects(
                &format!(
                    "bundle Beat {{ tag:Bit }} enum State {{A,B}} cell F<W:{kind}>(){{}} cell Top(){{place F<{ty}>()}}"
                ),
                MISMATCH,
            );
        }
    }
    rejects("cell F<T>(){} cell Top(){place F<8>()}", MISMATCH);
    rejects("bundle Beat {tag:Bit} cell T(x:in UInt<Beat>){}", MISMATCH);
}

#[test]
fn match_checks_last_arm_duplicates_reachability_and_coverage() {
    let source = |arms: &str| format!("enum E {{A,B,C}} map f(x:E)->Bit = match x {{{arms}}}");
    accepts(&source(".A=>0,.B=>1,.C=>0"));
    for (arms, reason) in [
        (".A=>0,.B=>1,.Bogus=>0", "Bogus"),
        (".A=>0,.B=>1", ".C"),
        (".A=>0,.A=>1,_=>0", "duplicate"),
        ("_=>1,.A=>0", "unreachable"),
    ] {
        let ds = diagnostics(&source(arms));
        assert!(ds.iter().any(|d| d.message.contains(reason)), "{ds:?}");
    }
    for (ty, arms) in [
        ("Bit", "0=>0"),
        ("UInt<2>", "0=>0,1=>1,2=>0"),
        ("UInt<9>", "0=>1"),
        ("Bits<3>", "0=>1,0=>0,_=>1"),
        ("SInt<3>", "-1=>1"),
    ] {
        rejects(
            &format!("map f(x:{ty})->Bit = match x {{{arms}}}"),
            "E_MIDDLE_INVALID_MATCH",
        );
    }
    rejects(
        "fn f(x:bool)->nat { match x { true=>1 } }",
        "E_MIDDLE_INVALID_MATCH",
    );
    accepts("fn f(x:bool)->nat { match x { true=>1, false=>0 } }");
    accepts("map f(x:SInt<2>)->Bit = match x {-2=>1,-1=>0,0=>0,1=>1}");
    accepts("map f(x:Bits<2>)->Bit = match x {0=>1,1=>0,2=>0,3=>1}");
    accepts("map f(x:UInt<20>)->Bit = match x {0=>1,_=>0}");
}

#[test]
fn reset_mode_polarity_and_domain_are_part_of_the_port_type() {
    for op in ["place", "inplace"] {
        let design = |ty: &str| {
            format!(
                "cell Child<D:Domain>(rst:in Reset<D>){{}} cell Top<A:Domain,B:Domain>(rst:in {ty}){{{op} Child<B>(rst:rst)}}"
            )
        };
        for ty in [
            "Reset<A>",
            "Reset<B,Async,ActiveLow>",
            "Reset<B,Sync,ActiveLow>",
            "Reset<B,Async,ActiveHigh>",
        ] {
            rejects(&design(ty), MISMATCH);
        }
        accepts(&design("Reset<B,Sync,ActiveHigh>"));
    }
    rejects(
        "cell Top<A:Domain,B:Domain>(ca:in Clock<A>,ra:in Reset<A>,x:in Bit){reg qa:Bit reset(ra,0) next qa:=x signal bad:Reset<B>:=qa}",
        "E_MIDDLE_CDC_VIOLATION",
    );
}

#[test]
fn explicit_builtin_types_local_constants_and_reset_inputs_are_checked() {
    rejects("cell T()->y:UInt<8> { y:=zero<UInt<4>>() }", MISMATCH);
    rejects(
        "cell T()->y:UInt<8> { const K:nat=128*2 y:=K }",
        "E_MIDDLE_LITERAL_OUT_OF_RANGE",
    );
    rejects(
        "cell T(clk:in Clock,bad:in Bit){reg r:Bit reset(bad,0) next r:=1}",
        "E_MIDDLE_CDC_VIOLATION",
    );
}

#[test]
fn folded_negative_expressions_and_extra_width_arguments_are_rejected() {
    for expr in ["0-1", "-(1+1)", "255+1"] {
        rejects(
            &format!("cell Top()->y:UInt<8>{{ y:={expr} }}"),
            "E_MIDDLE_LITERAL_OUT_OF_RANGE",
        );
    }
    rejects("cell Top()->y:UInt<8,Bit>{y:=1}", MISMATCH);
}

const RANGE: &str = "E_MIDDLE_LITERAL_OUT_OF_RANGE";

#[test]
fn next_uses_the_lexically_visible_register() {
    for predicate in ["false", "true"] {
        let cell = |w| {
            format!(
                "cell T(clk:in Clock,x:in UInt<{w}>){{reg q:UInt<4> if {predicate}{{let q=x}} next q:=x}}"
            )
        };
        rejects(&cell(8), MISMATCH);
        accepts(&cell(4));
    }
}

#[test]
fn branch_types_constrain_literals_before_the_result_is_wrapped() {
    for expr in ["select{c=>16,default=>a}", "match c{0=>a,1=>16}"] {
        for body in [format!("let t={expr} y:=t"), format!("y:=({expr})+a")] {
            let cell = format!("cell T(c:in Bit,a:in UInt<4>)->y:UInt<4>{{{body}}}");
            rejects(&cell, RANGE);
            accepts(&cell.replace("16", "15"));
        }
    }
    rejects(
        "cell T(x:in UInt<4>)->y:Bit{y:=select{x=>1,default=>0}}",
        "E_MIDDLE_SELECT_GUARD_REQUIRES_BIT",
    );
    accepts("cell T(x:in Bit)->y:Bit{y:=select{x=>1,default=>0}}");
}

#[test]
fn concrete_specializations_recheck_the_body_and_patterns() {
    for op in ["place", "inplace"] {
        let cell = format!(
            "cell C<W:nat>()->y:UInt<W>{{y:=256}} cell T()->z:UInt<8>{{let t={op} C<8>() z:=t}}"
        );
        rejects(&cell, RANGE);
        accepts(&cell.replace("256", "255"));
        let cell =
            format!("cell C<N:nat>()->y:Bit{{y:=N}} cell T()->z:Bit{{let t={op} C<2>() z:=t}}");
        rejects(&cell, RANGE);
        accepts(&cell.replace("C<2>", "C<1>"));
    }
    let map = "map C<W:nat>()->UInt<W> = 256 cell T()->y:UInt<8>{y:=C<8>()}";
    rejects(map, RANGE);
    accepts(&map.replace("256", "255"));
    let pat = "map bad<W:nat>(x:UInt<W>)->Bit=match x {16=>1,_=>0} cell T(x:in UInt<4>)->y:Bit{y:=bad<4>(x)}";
    rejects(pat, RANGE);
    accepts(&pat.replace("16", "15"));
}

#[test]
fn static_errors_are_checked_only_for_selected_instances() {
    for (kind, cond, bad, good) in [("nat", "N < 1", "0", "1"), ("bool", "N", "true", "false")] {
        for rest in ["", " signal t:Bit:=0"] {
            let design = |value| {
                format!(
                    r#"cell F<N:{kind}>(){{if {cond}{{compile_error("invalid depth"){rest}}}}}
                 cell Outer<K:{kind}>(){{place F<K>()}} cell Top(){{place Outer<{value}>()}}"#
                )
            };
            let ds = diagnostics(&design(bad));
            assert!(
                ds.iter()
                    .any(|d| d.code.as_deref() == Some("E_MIDDLE_COMPILE_ERROR")
                        && d.message.contains("invalid depth")),
                "{ds:?}"
            );
            accepts(&design(good));
        }
    }
}

#[test]
fn kind_checks_include_defaults_lengths_and_explicit_builtin_arguments() {
    for src in [
        "bundle Beat{x:Bit} cell T<W:nat=Beat,>(a:in UInt<W>){}",
        "bundle Beat{x:Bit} cell T(a:in [Beat]Bit){}",
        "bundle Packet<W:nat>{x:UInt<W>} cell T(a:in Packet){}",
        "bundle Beat{x:Bit} cell T()->y:UInt<8>{y:=zero<UInt<Beat>>()}",
    ] {
        rejects(src, MISMATCH);
    }
    accepts(
        "bundle Packet<W:nat>{x:UInt<W>} cell T<W:nat=4,>(a:in [W]Packet<W>)->y:UInt<8>{y:=zero<UInt<8>>()}",
    );
}

#[test]
fn constant_initializers_check_declared_ranges_and_every_pattern() {
    for (expr, valid) in [
        ("match false {true=>1}", "match false {true=>1,false=>0}"),
        ("match E.B{.A=>1,.Bogus=>0}", "match E.B{.A=>1,.B=>0,.C=>1}"),
        ("match 1 {0=>0}", "match 1 {0=>0,1=>1}"),
    ] {
        for declaration in [
            "enum E{A,B,C} const X:nat=EXPR cell T(){}",
            "enum E{A,B,C} cell T(){const X:nat=EXPR}",
        ] {
            rejects(&declaration.replace("EXPR", expr), "E_MIDDLE_INVALID_MATCH");
            accepts(&declaration.replace("EXPR", valid));
        }
    }
    for source in [
        "const X:UInt<4> = 16 cell T(){}",
        "cell T(){const X:UInt<4> = 16}",
    ] {
        rejects(source, RANGE);
        accepts(&source.replace("16", "15"));
    }
}

#[test]
fn hardware_constants_fold_references_negation_and_bitwise_operators() {
    for expr in [
        "-K",
        "-L",
        "256 or 1",
        "255 xor 256",
        "257 and 256",
        "L+255",
    ] {
        rejects(
            &format!("const K:nat=1 cell T()->y:UInt<8>{{const L:nat=K y:={expr}}}"),
            RANGE,
        );
    }
    accepts("const K:nat=1 cell T()->y:SInt<8>{const L:nat=K y:=-L}");
    accepts(
        "cell T(i:in UInt<8>)->y:UInt<8>{const K:nat=7 const N:nat=K+1 signal w:UInt<N>:=i y:=w}",
    );
}

#[test]
fn natural_constants_saturate_each_subtraction_before_hardware_range_checks() {
    for init in ["1-3", "diff(1)"] {
        for annotation in [":nat", ""] {
            let header = format!(
                "fn diff(n:nat)->nat{{return n-3}} const A{annotation}={init} const B:nat=A+1"
            );
            let cell = |expr, ty| format!("{header} cell T()->q:{ty}{{q:={expr}}}");
            accepts(&cell("A", "UInt<8>"));
            accepts(&cell("B", "Bit"));
            accepts(&cell("B-3", "SInt<8>"));
            rejects(&cell("B-3", "UInt<8>"), RANGE);
            rejects(&cell("-B", "UInt<8>"), RANGE);
            rejects(&cell("B+255", "UInt<8>"), RANGE);
        }
    }
    for (ty, limit) in [
        ("Bit", 2),
        ("Bits<3>", 8),
        ("UInt<8>", 256),
        ("SInt<8>", 128),
    ] {
        let cell = |n| format!("const A:nat=(1-3)+{n} cell T()->q:{ty}{{q:=A}}");
        accepts(&cell(limit - 1));
        let errors = diagnostics(&cell(limit));
        assert!(
            errors.iter().any(|d| d.code.as_deref() == Some(RANGE)
                && d.message.contains(&format!("literal {limit} out of range"))),
            "{errors:?}"
        );
    }
}

#[test]
fn invalid_natural_initializers_are_rejected_before_conversion_to_hardware() {
    for init in [
        "-1",
        "-(1+1)",
        "(18446744073709551616)",
        "(18446744073709551615+1)-1",
        "9223372036854775808*2",
        "1<<64",
        "2<<63",
        "min(8,18446744073709551615+1)",
    ] {
        for source in [
            format!("const N:nat={init} cell T(){{}}"),
            format!("const N={init} cell T(){{}}"),
            format!("cell T(){{const N:nat={init}}}"),
            format!("cell T(){{const N={init}}}"),
        ] {
            let errors = diagnostics(&source);
            assert!(
                errors.iter().any(
                    |d| d.code.as_deref() == Some(MISMATCH) && d.message.contains("64-bit nat")
                ),
                "{source}\n{errors:?}"
            );
        }
    }
    for op in ["/", "%"] {
        rejects(
            &format!("const N:nat=1{op}(1-3) cell T(){{}}"),
            "E_MIDDLE_INVALID_CONST_BINARY",
        );
    }
    accepts("const A:nat=-(1-3) cell T()->q:UInt<64>{const B:nat=18446744073709551615 q:=B+A}");
    accepts("const A:nat=select{true=>7,default=>1/0} cell T()->q:UInt<3>{q:=A}");
    accepts("cell T()->q:SInt<8>{q:=(-3)+1}");
    for mode in ["place", "inplace"] {
        let cell = |n| {
            format!(
                "cell T<N:nat=0>(){{if N>0 {{const D:nat=1/N const K:nat=18446744073709551614+N}}}}
                 cell Top(){{{mode} T<{n}>()}}"
            )
        };
        accepts(&cell(0));
        accepts(&cell(1));
        rejects(&cell(2), MISMATCH);
    }
}

#[test]
fn dependent_defaults_resolve_in_the_instantiated_scope() {
    for op in ["place", "inplace"] {
        let source = format!(
            "cell C<W:nat=8,V:nat=W,>(x:in UInt<V>)->z:UInt<V>{{z:=x}} cell T(x:in UInt<4>)->y:UInt<4>{{let v={op} C<4>(x) y:=v}}"
        );
        accepts(&source);
        rejects(&source.replace("C<4>", "C<5>"), MISMATCH);
    }
}

#[test]
fn reset_input_is_not_bit_data_for_a_release_register() {
    rejects("@cdc_sync(r,o,c) cell Bridge<D:Domain>(c:in Clock<D>,r:in Reset<D,Async,ActiveHigh>)->o:Reset<D>{
        reg s1:Bit reset(r,1) reg s2:Bit reset(r,1) next s1:=0 next s2:=r o:=s2 }",MISMATCH);
}

#[test]
fn computed_interface_dimensions_do_not_specialize_to_generic_defaults() {
    let cell = "interface Pins<N:nat>{lanes:[N / 8] Bit view sink{in lanes}}
    cell Capture<W:nat=32>(clk:in Clock,rst:in Reset,en:in Bit,up:in Pins<W>.sink)->held:[W / 8] Bit {
        reg data:[W / 8] Bit reset(rst,zero<[W / 8] Bit>())
        next data:=select priority{en=>up.lanes,default=>data,}
        held:=data
    }";
    accepts(cell);
    accepts(&cell.replace("W:nat=32", "W:nat=64"));
    accepts(
        &cell
            .replace("Pins<W>", "Pins<64>")
            .replace("[W / 8]", "[8]"),
    );
    rejects(
        &cell
            .replace("Pins<W>", "Pins<64>")
            .replace("[W / 8]", "[4]"),
        MISMATCH,
    );
    rejects(&cell.replace("[W / 8]", "[W / 4]"), MISMATCH);
}

#[test]
fn computed_array_lengths_follow_cell_and_map_arguments_and_results() {
    let pass = "cell Pass<N:nat>(x:in [N / 8] Bit)->y:[N / 8] Bit { y:=x }
    cell Top(x:in [4] Bit)->y:[4] Bit { let result=place Pass<32>(x:x) y:=result }";
    accepts(pass);
    rejects(&pass.replace("Pass<32>", "Pass<16>"), MISMATCH);
    rejects(&pass.replace("y:[4]", "y:[8]"), MISMATCH);
    accepts(
        "map echo<N:nat>(x:[N / 8] Bit)->[N / 8] Bit = x
        cell Top<W:nat=32>(x:in [W / 8] Bit)->y:[W / 8] Bit { y:=echo<W>(x) }",
    );
    accepts(
        "interface Bus<N:nat>{lanes:[N / 8] Bit view sink{in lanes}}
        cell Read<N:nat>(bus:in Bus<N>.sink)->y:[N / 8] Bit { y:=bus.lanes }
        cell Top(bus:in Bus<32>.sink)->y:[4] Bit { let r=place Read<32>(bus:bus) y:=r }",
    );
}

#[test]
fn calls_in_static_branches_only_check_the_selected_specialization() {
    for op in ["place", "inplace"] {
        for call in [
            format!("{op} Guard<0>()"),
            format!("let x={op} Guard<0>()"),
            format!("signal x:Bit:={op} Guard<0>()"),
        ] {
            let decl = format!(
                r#"
cell Guard<W:nat>() -> bit:Bit {{
    if W == 0 {{ compile_error("zero width") }}
    bit:=1
}}
cell Outer<ACTIVE:bool=true>() {{
    if !ACTIVE {{ }} else {{ if true {{ {call} }} }}
}}
"#
            );
            accepts(&decl);
            accepts(&format!("{decl} cell Top(){{place Outer<false>()}}"));
            rejects(
                &format!("{decl} cell Top(){{place Outer()}}"),
                "E_MIDDLE_COMPILE_ERROR",
            );
        }
    }
}

#[test]
fn recursive_specializations_check_the_base_case_and_report_the_call_chain() {
    let decl = r#"
cell Down<N:nat, FAIL:bool=false>() {
    if N > 1 {
        const REST:nat = N - 1
        place Down<REST,FAIL>()
        place Down<REST,FAIL>()
    } else {
        if FAIL { compile_error("base case failed") }
    }
}
cell Pair<N:nat, FAIL:bool>() {
    place Down<N>()
    place Down<N,FAIL>()
}
"#;
    accepts(&format!("{decl} cell Top(){{place Pair<128,false>()}}"));
    let src = format!("{decl} cell Top(){{place Pair<128,true>()}}");
    let ds = diagnostics(&src);
    assert_eq!(ds.len(), 1, "{ds:?}");
    let failure = &ds[0];
    assert_eq!(failure.code.as_deref(), Some("E_MIDDLE_COMPILE_ERROR"));
    assert!(failure.message.contains("base case failed"));
    let calls: Vec<_> = failure
        .related
        .iter()
        .map(|site| &src[site.span.start..site.span.end])
        .collect();
    assert_eq!(calls, ["Pair<128,true>", "Down<N,FAIL>", "Down<REST,FAIL>"]);
}

#[test]
fn unbounded_specializations_report_the_existing_const_evaluation_limit() {
    for source in [
        "cell Grow<N:nat>() { const NEXT:nat=N+1 place Grow<NEXT>() } cell Top(){place Grow<1>()}",
        "cell Grow<T>() { place Grow<[2]T>() } cell Top(){place Grow<Bit>()}",
    ] {
        rejects(source, "E_MIDDLE_CONST_STEP_LIMIT");
    }
}

#[test]
fn symbolic_guards_can_have_a_decisive_right_operand() {
    for (expr, selected) in [
        ("B || true", true),
        ("B && false", false),
        ("B && true", false),
        ("B || false", false),
    ] {
        let src = format!(
            r#"cell Conditional<B:bool>() {{
                if {expr} {{ compile_error("always") }}
            }}"#,
        );
        if selected {
            rejects(&src, "E_MIDDLE_COMPILE_ERROR");
        } else {
            accepts(&src);
        }
    }
    rejects(
        r#"cell S<B:bool>(){if B && false {} else {compile_error("always")}}"#,
        "E_MIDDLE_COMPILE_ERROR",
    );
}

#[test]
fn static_loop_guards_check_only_the_iterations_that_exist() {
    for body in [
        r#"for i in 0..N { if i == 2 { compile_error("lane two") } }"#,
        "for i in 0..N { place Guard<i>() }",
        "for i in 0..N { const K:nat=i let bit=inplace Guard<K>() }",
        "for i in 0..N { if i == 2 { place Guard() } }",
        "for i in 0..N { for j in i..N { if j == 2 { place Guard<j>() } } }",
        "let a=for i in 0..N { place Guard<i>() }",
        r#"var total:nat=0 for i in 0..N { total=total+1 }
           if total == 3 { compile_error("lane two") }"#,
    ] {
        let decl = format!(
            r#"cell Guard<I:nat=2>() -> value:Bit {{
                if I == 2 {{ compile_error("lane two") }}
                value:=1
            }}
            cell Outer<N:nat>() {{ {body} }}"#,
        );
        accepts(&decl);
        for n in [0, 2] {
            accepts(&format!("{decl} cell Top() {{ place Outer<{n}>() }}"));
        }
        let source = format!("{decl} cell Top() {{ place Outer<3>() }}");
        let errors = diagnostics(&source);
        assert_eq!(errors.len(), 1, "{source} {errors:?}");
        assert_eq!(errors[0].code.as_deref(), Some("E_MIDDLE_COMPILE_ERROR"));
        assert!(errors[0].message.contains("lane two"));
    }
    accepts("cell Plain(){} cell Big(){for k in 0..20000 {place Plain()}}");
    accepts(
        r#"cell Wide(x:in [20000]Bit)->y:[20000]Bit{
        for i in 0..20000 { y[i]:=x[i] }
    }"#,
    );
    rejects(
        r#"cell Bounded(){for i in 0..10001 {if i == 20000 {compile_error("never")}}}"#,
        "E_MIDDLE_CONST_STEP_LIMIT",
    );
}

#[test]
fn concrete_call_arguments_follow_mutable_scalar_assignments_and_joins() {
    for op in ["place", "inplace"] {
        let decl = format!(
            r#"cell Guard<I:nat, ACTIVE:bool>() {{
                if ACTIVE && I == 0 {{compile_error("zero")}}
            }}
            cell Wrapper<N:nat, E:bool>() {{
                var active:bool=false
                var width:nat=0
                {op} Guard<width,active>()
                width=N
                if E {{ width=width-1 active=true }}
                {op} Guard<width,active>()
            }}"#,
        );
        accepts(&decl);
        for args in ["1,false", "2,true"] {
            accepts(&format!("{decl} cell Top(){{place Wrapper<{args}>()}}"));
        }
        let source = format!("{decl} cell Top(){{place Wrapper<1,true>()}}");
        let ds = diagnostics(&source);
        assert_eq!(ds.len(), 1, "{source} {ds:?}");
        assert_eq!(ds[0].code.as_deref(), Some("E_MIDDLE_COMPILE_ERROR"));
        assert_eq!(
            ds[0].related.last().unwrap().span.start,
            source.rfind("Guard<").unwrap()
        );
    }
}
