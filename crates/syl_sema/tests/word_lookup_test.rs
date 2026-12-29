use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn assert_selects_true(declarations: &str) {
    for (yes, no) in [(1, 257), (257, 1)] {
        let source = format!("{declarations} if P{{q:={yes}}}else{{q:={no}}}}}");
        let file = SourceParser::new(&source).parse_file().unwrap();
        let diagnostics = SemanticSession::new(&[file]).diagnostics();
        if yes == 1 {
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:?}");
        } else {
            let [error] = diagnostics.as_slice() else {
                panic!("{source}\n{diagnostics:?}");
            };
            assert_eq!(error.code.as_deref(), Some("E_MIDDLE_LITERAL_OUT_OF_RANGE"));
            assert_eq!(&source[error.span.start..error.span.end], "257");
        }
    }
}

#[test]
fn repeated_named_widths_keep_signed_unsigned_and_natural_domains_distinct() {
    for width in [8, 64, 65, 256] {
        assert_selects_true(&format!(
            r#"
            const W:nat={width}
            fn same(x:SInt<W>,y:SInt<W>)->bool{{x==y}}
            fn yes(x:bool)->bool{{x}}
            const Negative:SInt<W>=1-3
            const Alias:SInt<W>=Negative
            const Raw:UInt<W>=as_uint(Alias)
            const Sign:bool=Alias<0
            const High:bool=Raw>0
            const N:nat=1-3
            const FromNat:SInt<W>=N
            cell T()->q:UInt<8>{{
                const P:bool=yes(Sign) && High && same(Negative,Alias) && same(FromNat,0)
            "#,
        ));
    }
}

#[test]
fn local_words_resolve_by_identity_in_guards_values_and_function_calls() {
    for width in [8, 64, 65, 256] {
        assert_selects_true(&format!(
            r#"
            const A:SInt<{width}>=7
            fn global()->SInt<{width}>{{A}}
            fn keep(X:SInt<{width}>)->SInt<{width}>{{X}}
            fn same(X:SInt<{width}>,Y:SInt<{width}>)->bool{{X==Y}}
            cell T()->q:UInt<8>{{
                const A:SInt<{width}>=1-3
                const X:SInt<{width}>=keep(A)
                const En:Bit=1
                const G:SInt<{width}>=global()
                const Chosen=keep(match A{{
                    -2=>select priority{{En=>X,default=>0}},
                    _=>0
                }})
                const P:bool=same(Chosen,-2) && same(keep(X+1),-1) && same(G,7)
            "#,
        ));
    }
}
