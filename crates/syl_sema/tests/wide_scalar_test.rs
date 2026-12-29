use syl_sema::SemanticSession;
use syl_sema::ir::const_mir::{ConstEvalEnv, ConstMirBuilder, ConstValue};
use syl_syntax::SourceParser;

fn values(source: &str, mut check: impl FnMut(&str, ConstValue)) {
    let files = [SourceParser::new(source).parse_file().unwrap()];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    assert!(
        checked.diagnostics().is_empty(),
        "{source} {:?}",
        checked.diagnostics()
    );
    let tir = checked.tir().unwrap().design();
    let builder = ConstMirBuilder::new(tir);
    let program = builder.build().unwrap();
    let mut evaluator = program.evaluator();
    for (&def, item) in tir.hir().consts() {
        let expr = builder.lower_const_expr(def, &item.value);
        let mut env = ConstEvalEnv::with_owner(Some(def));
        let value = evaluator
            .expr_value(&expr, &mut env)
            .unwrap_or_else(|e| panic!("{} in {source}: {e:?}", item.name));
        check(&item.name, value);
    }
}

fn assert_word(value: ConstValue, width: u64, signed: bool, limbs: &[u64]) {
    let ConstValue::Word(word) = value else {
        panic!("wanted {width}-bit signed={signed}, got {value:?}");
    };
    assert_eq!((word.width(), word.is_signed()), (width, signed));
    assert_eq!(word.limbs(), limbs);
}

fn reject(source: &str, expected: &str, span: &str) {
    let files = [SourceParser::new(source).parse_file().unwrap()];
    let diagnostics = SemanticSession::new(&files).diagnostics();
    let [error] = diagnostics.as_slice() else {
        panic!("{source}\n{diagnostics:?}");
    };
    assert_eq!(error.code.as_deref(), Some(expected), "{source} {error:?}");
    assert_eq!(&source[error.span.start..error.span.end], span);
}

#[test]
fn full_width_boundaries_survive_calls_aliases_and_typed_wrap() {
    for width in [65u64, 127, 128, 256] {
        let high = width - 1;
        let source = format!(
            r#"
            fn keep(x:SInt<{width}>)->SInt<{width}>{{x}}
            fn same(x:SInt<{width}>,y:SInt<{width}>)->bool{{x==y}}
            const High:UInt<{width}> = 1 << {high}
            const Min:SInt<{width}> = -(1 << {high})
            const Max:SInt<{width}> = Min - 1
            const Alias = (Max)
            const Next = keep(keep(Alias+1))
            const Wrap:UInt<{width}> = High * 2
            const Minus:SInt<{width}> = 1-3
            const Different:bool = same(Next,0)
            const Same:bool = same(Min,Next)
            const Negative:bool = Minus < 0
            const N:nat = 1-3
            const Natural:SInt<{width}> = N
            const FromNat = keep(N)
            const Selected = keep(match Minus{{-2 => Min, _ => 0}})
            const Chosen = keep(match High{{0 => 0, _ => Min}})
        "#
        );
        let mut sign = vec![0; width.div_ceil(64) as usize];
        let mut all = vec![u64::MAX; sign.len()];
        let bit = 1u64 << (high % 64);
        *sign.last_mut().unwrap() = bit;
        *all.last_mut().unwrap() = bit - 1;
        let mut minus = all.clone();
        *minus.last_mut().unwrap() |= bit;
        minus[0] -= 1;
        values(&source, |name, value| match name {
            "High" => assert_word(value, width, false, &sign),
            "Min" | "Next" | "Selected" | "Chosen" => assert_word(value, width, true, &sign),
            "Max" | "Alias" => assert_word(value, width, true, &all),
            "Minus" => assert_word(value, width, true, &minus),
            "Wrap" => assert_word(value, width, false, &vec![0; sign.len()]),
            "Natural" | "FromNat" => assert_word(value, width, true, &vec![0; sign.len()]),
            "N" => assert_eq!(value, ConstValue::Nat(0)),
            "Same" | "Negative" => assert_eq!(value, ConstValue::Bool(true)),
            "Different" => assert_eq!(value, ConstValue::Bool(false)),
            _ => panic!("unexpected {name}"),
        });
    }
}

#[test]
fn typed_operands_wrap_at_each_operator_and_preserve_signedness() {
    let source = r#"
        fn echo(x:UInt<256>)->UInt<256>{x}
        const One:UInt<256> = 1
        const A:UInt<256> = (One << 128) - 1
        const B:UInt<256> = A * A
        const Quot = echo(B / A)
        const Rem = echo(B % A)
        const Wrapped = echo(((One << 255)*2)/2)
        const Exact = echo(((1 << 255)*2)/2)
        const D:SInt<256> = -9
        const Div:SInt<256> = D / 2
        const SignedRem:SInt<256> = D % 2
        const Arithmetic:SInt<256> = D >>> 255
        const SignedShift:SInt<256> = D >> 255
        const Logical:UInt<256> = as_uint(D) >> 255
        const Forced:UInt<256> = as_uint(D) >>> 255
        const Masked = echo((A and B) xor One)
        const Full:UInt<128> = 0xffffffffffffffff_ffffffffffffffff
        const Zero = echo(zext<256>(Full))
        const Extended = echo(sext<256>(Full))
        const Truncated = truncate<64>(A)
        const Narrow = truncate<65>(as_sint(Extended))
        const Resized = resize<256>(Narrow)
    "#;
    let m = u64::MAX;
    values(source, |name, value| match name {
        "One" => assert_word(value, 256, false, &[1, 0, 0, 0]),
        "A" | "Quot" | "Zero" => assert_word(value, 256, false, &[m, m, 0, 0]),
        "B" => assert_word(value, 256, false, &[1, 0, m - 1, m]),
        "Rem" | "Masked" | "Wrapped" => assert_word(value, 256, false, &[0; 4]),
        "Exact" => assert_word(value, 256, false, &[0, 0, 0, 1 << 63]),
        "D" => assert_word(value, 256, true, &[m - 8, m, m, m]),
        "Div" => assert_word(value, 256, true, &[m - 3, m, m, m]),
        "SignedRem" | "Arithmetic" | "SignedShift" | "Resized" => {
            assert_word(value, 256, true, &[m; 4])
        }
        "Logical" => assert_word(value, 256, false, &[1, 0, 0, 0]),
        "Full" => assert_word(value, 128, false, &[m, m]),
        "Extended" | "Forced" => assert_word(value, 256, false, &[m; 4]),
        "Truncated" => assert_eq!(value, ConstValue::Nat(m)),
        "Narrow" => assert_word(value, 65, true, &[m, 1]),
        _ => panic!("unexpected {name}"),
    });
}

#[test]
fn untyped_out_of_range_values_fail_at_the_source_expression() {
    for width in [65, 127, 128, 256] {
        for (ty, expr) in [
            ("SInt", format!("1 << {}", width - 1)),
            ("SInt", format!("-(1 << {}) - 1", width - 1)),
            ("UInt", "-1".into()),
            ("UInt", format!("1 << {width}")),
        ] {
            let source = format!("const Wrong:{ty}<{width}> = {expr}");
            reject(&source, "E_MIDDLE_LITERAL_OUT_OF_RANGE", &expr);
        }
    }
}

#[test]
fn selected_high_and_negative_patterns_drive_the_same_tir_branch() {
    for declarations in [
        "const V:SInt<256> = 1-3 const A:SInt<256>=match V{-2=>V,_=>0}",
        "const V:SInt<256> = -(1 << 255) const A:SInt<256>=match V{0=>0,_=>V}",
    ] {
        for local in [false, true] {
            let (top, body) = if local {
                ("", declarations)
            } else {
                (declarations, "")
            };
            let source = format!(
                "fn same(a:SInt<256>,b:SInt<256>)->bool{{a==b}} {top} cell T()->q:UInt<8>{{{body} const P:bool=same(A,V) if P{{q:=257}}else{{q:=0}}}}"
            );
            reject(&source, "E_MIDDLE_LITERAL_OUT_OF_RANGE", "257");
        }
    }
}

#[test]
fn oversized_values_and_operations_are_rejected_before_allocation() {
    let limit = "E_MIDDLE_CONST_WORD_LIMIT";
    reject("const X:UInt<1048577>=1", limit, "1");
    reject(
        "fn keep(a:UInt<1048577>)->UInt<1048577>{a} const X=keep(1)",
        limit,
        "1",
    );
    reject(
        "const X:UInt<256>=1 << 18446744073709551615",
        limit,
        "1 << 18446744073709551615",
    );
    reject(
        "const High:UInt<131136>=1 << 131135 const X:UInt<131136>=High*High",
        limit,
        "High*High",
    );
    let files = [
        SourceParser::new("cell T(a:in UInt<1048577>)->q:UInt<1048577>{q:=a}")
            .parse_file()
            .unwrap(),
    ];
    assert!(SemanticSession::new(&files).diagnostics().is_empty());
}

#[test]
fn shifts_use_the_source_sign_and_preserve_the_unsigned_result_type() {
    let source = r#"
        fn ss(x:SInt<8>)->SInt<8>{x}
        fn uu(x:UInt<8>)->UInt<8>{x}
        const V:SInt<8> = -125
        const U:UInt<8> = as_uint(V)
        const Signed = ss(V >> 3)
        const Forced = uu(U >>> 3)
        const Logical = uu(U >> 3)
        const Over = uu(U >>> 8)
        const StillUnsigned:bool = Forced > 0
    "#;
    values(source, |name, value| match name {
        "V" | "U" => assert_eq!(value, ConstValue::Nat(131)),
        "Signed" | "Forced" => assert_eq!(value, ConstValue::Nat(240)),
        "Logical" => assert_eq!(value, ConstValue::Nat(16)),
        "Over" => assert_eq!(value, ConstValue::Nat(255)),
        "StillUnsigned" => assert_eq!(value, ConstValue::Bool(true)),
        _ => panic!("unexpected {name}"),
    });
}

#[test]
fn the_largest_word_keeps_high_bits_and_a_huge_shift_count_is_bounded() {
    let source = r#"
        const H:UInt<1048576> = 1 << 1048575
        const Large:UInt<256> = 1 << 200
        const Zero:UInt<1048576> = H << Large
    "#;
    values(source, |name, value| {
        let ConstValue::Word(word) = value else {
            panic!("expected a complete word for {name}");
        };
        assert_eq!(word.limbs().len() as u64, word.width().div_ceil(64));
        match name {
            "Large" => assert_eq!(word.to_u128(), None),
            "H" => {
                assert_eq!(word.width(), 1 << 20);
                assert_eq!(word.limbs().last(), Some(&(1 << 63)));
                assert_eq!(word.to_u128(), None);
            }
            "Zero" => assert!(word.is_zero()),
            _ => panic!("unexpected {name}"),
        }
    });
}

#[test]
fn memory_initializers_never_silently_discard_high_bits() {
    let source = r#"
        fn hold(v:UInt<256>)->UInt<256>{v}
        const V:UInt<256> = 1 << 127
        const Word = hold(V)
        cell T()->q:UInt<256>{
            mem rom:[2] UInt<256> = [Word,0]
            q:=mem_read_comb(rom,0)
        }
    "#;
    let files = [SourceParser::new(source).parse_file().unwrap()];
    assert!(SemanticSession::new(&files).diagnostics().is_empty());
    let invalid = source.replace("1 << 127", "1 << 128");
    let files = [SourceParser::new(&invalid).parse_file().unwrap()];
    let diagnostics = SemanticSession::new(&files).diagnostics();
    let [error] = diagnostics.as_slice() else {
        panic!("{diagnostics:?}");
    };
    assert_eq!(error.code.as_deref(), Some("E_MIDDLE_TYPE_MISMATCH"));
    assert!(error.message.contains("128-bit inline memory image"));
    assert_eq!(&invalid[error.span.start..error.span.end], "Word");
}

#[test]
fn conversions_use_the_lexical_width_inside_a_call_argument() {
    for width in ["W", "max(1,W)", "min(pow2(7),W)"] {
        for shadowed in ["", "const W:nat=65"] {
            let source = format!(
                r#"
                fn keep(v:UInt<127>)->UInt<127>{{v}}
                fn same(a:UInt<127>,b:UInt<127>)->bool{{a==b}}
                const Full:UInt<127>=(1 << 127)-1
                const Byte:UInt<8>=255
                {shadowed}
                cell T()->q:UInt<8>{{
                    const W:nat=127
                    const Y=keep(sext<{width}>(Byte))
                    const Good:bool=same(Y,Full)
                    if Good{{q:=257}}else{{q:=0}}
                }}
            "#
            );
            // Filling the high bits of a 65-bit word would leave the
            // comparison false when the global W shadows the local width.
            reject(&source, "E_MIDDLE_LITERAL_OUT_OF_RANGE", "257");
            let valid = source.replace("q:=257", "q:=1").replace("q:=0", "q:=257");
            let files = [SourceParser::new(&valid).parse_file().unwrap()];
            let diagnostics = SemanticSession::new(&files).diagnostics();
            assert!(diagnostics.is_empty(), "{valid} {diagnostics:?}");
        }
    }
}

#[test]
fn a_named_width_applies_to_the_initializer_and_to_function_arguments() {
    let source = r#"
        fn count(n:nat)->nat{n}
        const W:nat=count(65)
        fn keep(v:SInt<W>)->SInt<W>{v}
        fn same(a:SInt<W>,b:SInt<W>)->bool{a==b}
        const V:SInt<W>=1-3
        const A=keep(V)
        const B=keep(sext<W>(SInt<8>(-2)))
        const Small=truncate<8>(A)
        const Check:bool=same(V,B)
    "#;
    values(source, |name, value| match name {
        "W" => assert_eq!(value, ConstValue::Nat(65)),
        "V" | "A" | "B" => assert_word(value, 65, true, &[u64::MAX - 1, 1]),
        "Small" => assert_eq!(value, ConstValue::Nat(254)),
        "Check" => assert_eq!(value, ConstValue::Bool(true)),
        _ => panic!("unexpected {name}"),
    });
}

#[test]
fn a_generic_default_is_not_a_concrete_scalar_width() {
    use syl_hir::{HirCallable, HirStmt};
    use syl_sema::ir::const_mir::ConstKind;

    let files = [
        SourceParser::new("cell G<W:nat=65>()->q:SInt<W>{const X:SInt<W>=1-3 q:=X}")
            .parse_file()
            .unwrap(),
    ];
    let session = SemanticSession::new(&files);
    let checked = session.check();
    assert!(
        checked.diagnostics().is_empty(),
        "{:?}",
        checked.diagnostics()
    );
    let tir = checked.tir().unwrap().design();
    let (&def, HirCallable::Cell(item)) = tir.hir().callables().iter().next().unwrap() else {
        panic!("expected a generic cell");
    };
    let HirStmt::Const { value, .. } = &item.body.stmts[0] else {
        panic!("expected a local constant");
    };
    let builder = ConstMirBuilder::new(tir);
    let program = builder.build().unwrap();
    let mut env = ConstEvalEnv::with_owner(Some(def));
    let expr = builder.lower_const_expr(def, value);
    assert_eq!(
        program.evaluator().expr_value(&expr, &mut env).unwrap(),
        ConstValue::Unknown(ConstKind::Nat)
    );
}
