use syl_sema::SemanticSession;
use syl_syntax::SourceParser;

fn diagnostics(src: &str) -> String {
    let ast = SourceParser::new(src).parse_file().expect(src);
    let checked = SemanticSession::new(&[ast]).check();
    checked
        .diagnostics()
        .iter()
        .map(|d| d.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn reject(src: &str, expected: &str) {
    let errors = diagnostics(src);
    assert!(errors.contains(expected), "{src}\n{errors}");
}

#[test]
fn a_complete_length_must_be_positive_representable_and_defined() {
    for expr in [
        "0",
        "4294967296",
        "N-1",
        "N-N",
        "N-2",
        "clog2(N)",
        "N+18446744073709551615",
        "N*4294967296",
        "2<<63",
        "N%0",
        "N/0",
    ] {
        reject(
            &format!("cell Top<N:nat=1>(x:in [{expr}]Bit){{}}"),
            "positive natural array length",
        );
        for mode in ["place", "inplace"] {
            let source = format!(
                "cell C<N:nat>()->q:[{expr}]Bit{{q:=zero<[{expr}]Bit>()}}
                cell Top(){{let v={mode} C<1>()}}"
            );
            reject(&source, "positive natural array length");
        }
    }
}

#[test]
fn packed_fields_are_checked_after_substituting_actual_widths() {
    for (field, expected) in [
        ("[N-2]Bit", "positive natural array length"),
        ("[N-1]Bit", "positive natural array length"),
        (
            "[N+18446744073709551615]Bit",
            "positive natural array length",
        ),
        ("[pow2(N+63)]Bit", "positive natural array length"),
        ("UInt<clog2(N)>", "positive natural bit width"),
        ("[65536]UInt<65536>", "representable packed bit width"),
    ] {
        reject(
            &format!(
                "@layout(packed) bundle Row<N:nat>{{x:{field}}}
            @layout(packed) bundle Table<M:nat>{{flag:Bit,row:Row<M>}}
            cell Top(x:in Table<1>){{}}"
            ),
            expected,
        );
    }
    reject(
        "@layout(packed) bundle Wide{a:UInt<4294967295>,b:Bit}
            cell Top(x:in Wide){}",
        "representable packed bit width",
    );
}

#[test]
fn zero_intermediate_values_and_unresolved_dimensions_remain_legal() {
    for expr in ["max(1,clog2(N))", "N+0", "N-N+1", "N-1+2", "1+N%1", "N/1"] {
        let source = format!(
            "@layout(packed) bundle Row<N:nat>{{x:[{expr}]Bit}}
            cell Top<M:nat=1>(x:in Row<M>){{}}"
        );
        assert_eq!(diagnostics(&source), "", "{source}");
    }
    assert_eq!(diagnostics("cell Top<N:nat>(x:in [N/8]Bit){}"), "");
}
