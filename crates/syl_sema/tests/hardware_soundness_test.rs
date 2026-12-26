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
