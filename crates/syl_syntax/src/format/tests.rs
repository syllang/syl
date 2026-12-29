use super::*;

#[test]
fn comments_and_strings_survive_layout() {
    let input = "//! café\n/// Flag\ncell   F(clk:in Clock, x:in UInt<8>){ // body\n log( \"value {x:#x}\" ) // tail\n }";
    let formatted = format_source(input);
    assert_eq!(
        formatted,
        "//! café\n/// Flag\ncell F(clk: in Clock, x: in UInt<8>) { // body\n    log(\"value {x:#x}\") // tail\n}\n"
    );
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn examples_keep_their_token_stream_and_parse() {
    let roots = ["std", "mvp", "soc", "std_user", "benchmarks"];
    for entry in roots.into_iter().flat_map(|root| {
        std::fs::read_dir(std::path::Path::new("../../examples").join(root)).unwrap()
    }) {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "syl") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let formatted = format_source(&source);
        assert_eq!(formatted, format_source(&formatted), "{}", path.display());
        assert!(
            crate::SourceParser::new(&formatted).parse_file().is_ok(),
            "{}",
            path.display()
        );
        let stream = |s: &str| {
            LosslessLexer::new(s)
                .lex_all()
                .unwrap()
                .into_iter()
                .filter(|t| t.kind != LexemeKind::Whitespace)
                .map(|t| t.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(stream(&source), stream(&formatted), "{}", path.display());

        // Add horizontal whitespace at every token boundary except a
        // right shift. Preserve comment contents and documentation breaks.
        let mut padded = String::new();
        let mut previous_gt = false;
        for lexeme in LosslessLexer::new(&source).lex_all().unwrap() {
            let gt = lexeme.kind == LexemeKind::Token(K::Gt);
            if lexeme.kind != LexemeKind::Whitespace && !(previous_gt && gt) {
                padded.push(' ');
            }
            padded.push_str(&lexeme.text);
            previous_gt = gt;
        }
        assert_eq!(format_source(&padded), formatted, "{}", path.display());
    }
}

fn check_layout(source: &str, expected: &str) {
    let formatted = format_source(source);
    assert_eq!(formatted, expected);
    assert_eq!(formatted, format_source(&formatted));
    for text in [source, formatted.as_str()] {
        crate::SourceParser::new(text)
            .parse_file()
            .unwrap_or_else(|diagnostics| panic!("{text}\n{diagnostics:?}"));
    }
}

#[test]
fn packed_slices_keep_colons_tight_without_joining_named_arguments_or_array_types() {
    let input = "cell Lanes<N:nat>(words:in [ N ][ 2 ] UInt<16>)->y:UInt<8>{
y:=words [ lane(i:0) ] [1] [15 : 8]
}";
    check_layout(
        input,
        "cell Lanes<N: nat>(words: in [N] [2] UInt<16>) -> y: UInt<8> {
    y := words[lane(i: 0)][1][15:8]
}
",
    );
}

#[test]
fn negative_literals_and_prefix_operators_stay_attached_to_operands() {
    check_layout(
        "fn diff(x:int)->int{return - (x- - 3)}",
        "fn diff(x: int) -> int {\n    return -(x - -3)\n}\n",
    );
    check_layout(
        "fn flag(x:int)->int{return match x{\n- 1=>- 2,\n_=>x% (3+1),\n}}",
        "fn flag(x: int) -> int {
    return match x {
        -1 => -2,
        _ => x % (3 + 1),
    }
}
",
    );
}

#[test]
fn contextual_keywords_keep_import_dots_tight_and_declarations_separate() {
    check_layout(
        "use std . bundle . ReadyValid
use struct . bundle . some ;
use std . struct // split path
 . Payload
bundle   Packet{data:Bit}
struct   Wrap{tag:Bit}
map field(p:Packet)->Bit=p . data",
        "use std.bundle.ReadyValid
use struct.bundle.some;
use std.struct // split path
    .Payload
bundle Packet {
    data: Bit
}
struct Wrap {
    tag: Bit
}
map field(p: Packet) -> Bit = p.data
",
    );
}

#[test]
fn qualified_generic_types_and_calls_remain_distinct_from_relations() {
    check_layout(
        "cell Wrap<D:Domain>(up:in std.stream.Stream<UInt<8>>.sink){
assert((a<3)&&(b>(1))||(c<=(9)))
let f=place Foo<UInt<8>,D>(v:up.payload)
}",
        "cell Wrap<D: Domain>(up: in std.stream.Stream<UInt<8>>.sink) {
    assert((a < 3) && (b > (1)) || (c <= (9)))
    let f = place Foo<UInt<8>, D>(v: up.payload)
}
",
    );
}

#[test]
fn adjacent_shift_tokens_and_indexed_part_selects_keep_their_grouping() {
    check_layout(
        "cell F(){y:=a>>b>>>(c)<<d[i + : w]}",
        "cell F() {\n    y := a >> b >>> (c) << d[i +: w]\n}\n",
    );
}

#[test]
fn hang_operator_chains_once_and_align_nested_closers_with_the_opening_line() {
    check_layout(
        "map flags(a:Bit,b:Bit,c:Bit)->Bit=
a and // first gate
// next gate
b and
c
cell Check(a:in Bit,b:in Bit,c:in Bit){
signal flag:Bit:=
flags(
a:a,
b:b,
c:c,
)
assert(flag or (a and
b),\"ready\")
assert(a
or b
or c)
}",
        "map flags(a: Bit, b: Bit, c: Bit) -> Bit =
    a and // first gate
    // next gate
    b and
    c
cell Check(a: in Bit, b: in Bit, c: in Bit) {
    signal flag: Bit :=
        flags(
            a: a,
            b: b,
            c: c,
        )
    assert(flag or (a and
        b), \"ready\")
    assert(a
        or b
        or c)
}
",
    );
}

#[test]
fn retain_compact_selects_and_indent_explicit_multiline_selects() {
    check_layout(
        "cell M(en:in Bit,word:in UInt<8>)->y:UInt<4>{
signal lo:UInt<4>:=select priority{en=>word[3:0],default=>0,}
y:=
select unique{
en=>word[7:4], // high
default=>lo,
}
}",
        "cell M(en: in Bit, word: in UInt<8>) -> y: UInt<4> {
    signal lo: UInt<4> := select priority { en => word[3:0], default => 0, }
    y :=
        select unique {
            en => word[7:4], // high
            default => lo,
        }
}
",
    );
}

#[test]
fn indent_multiline_generics_and_generated_instances_with_doc_comments() {
    check_layout(
        "cell Lanes<
 /// lanes
  N:nat=4,
  D:Domain,
>(
clk:in Clock<D>,
words:in[N]UInt<8>,
){
let links=
for i in 0..N{
place Lane<D>(clk:clk,data:words[i])
}
}",
        "cell Lanes<
    /// lanes
    N: nat = 4,
    D: Domain,
>(
    clk: in Clock<D>,
    words: in [N] UInt<8>,
) {
    let links =
        for i in 0..N {
            place Lane<D>(clk: clk, data: words[i])
        }
}
",
    );
}

#[test]
fn anchor_generated_blocks_on_control_keywords_and_keep_short_guards_compact() {
    check_layout(
        "cell C<N:nat>(a:in[N]Bit,y:out[N]Bit){
if N==0{compile_error(\"empty\")}
if N>0&&
N<=4{
for i in 0..N{y[i]:=a[i]}
}
}",
        "cell C<N: nat>(a: in [N] Bit, y: out [N] Bit) {
    if N == 0 { compile_error(\"empty\") }
    if N > 0 &&
        N <= 4 {
        for i in 0..N { y[i] := a[i] }
    }
}
",
    );
}

#[test]
fn dependent_defaults_and_shift_operators_keep_their_distinct_angle_roles() {
    let source = "cell Shift<
    W: nat = 8,
    F: nat = max(1, clog2(W)),
>(x: in SInt<W>) -> y: SInt<W> {
    const SHIFT_DOWN: nat = max(F, W) - F
    signal quotient: SInt<W> := x >> SHIFT_DOWN
    y := quotient
}
";
    check_layout(source, source);
    for shift in [">> 1", ">>> (1)"] {
        let shifted = format!("cell Config<N: nat = 8 {shift},>() {{}}\n");
        check_layout(&shifted, &shifted);
    }
}

#[test]
fn crlf_comments_doc_attachment_and_final_newline_survive_layout() {
    let input =
        "//! café\r\n\r\n/// 运算\r\ncell   M(a:in Bit) { // ready?\r\nassert(a)\r\n}\r\n// eof";
    let expected = "//! café\r\n\r\n/// 运算\r\ncell M(a: in Bit) { // ready?\r\n    assert(a)\r\n}\r\n// eof\r\n";
    check_layout(input, expected);
    let file = crate::SourceParser::new(expected).parse_file().unwrap();
    assert_eq!(file.doc.as_deref(), Some("café"));
    let crate::Item::Cell(cell) = &file.items[0] else {
        panic!("expected a cell");
    };
    assert_eq!(cell.doc.as_deref(), Some("运算"));
}

#[test]
fn incomplete_overlays_with_mismatched_closers_are_unchanged() {
    for source in [
        "cell M(){ if enabled { log(x } }",
        "cell M(){ y:=a[i) }",
        "cell   M() {} }",
    ] {
        assert_eq!(format_source(source), source);
    }
    // Unfinished groups at the end of a document remain usable.
    assert_eq!(format_source("cell M(){log(x"), "cell M() {\n    log(x\n");
}

#[test]
fn generic_and_comparison_delimiters_are_distinct() {
    let input =
        "cell Test<N:nat>(a:in UInt<N>){assert(a<3 and a>0)\nlet b=place Other<UInt<8>>(a:a)}";
    let formatted = format_source(input);
    assert!(
        formatted.contains("Test<N: nat>(a: in UInt<N>)"),
        "{formatted}"
    );
    assert!(formatted.contains("assert(a < 3 and a > 0)"), "{formatted}");
    assert!(
        formatted.contains("place Other<UInt<8>>(a: a)"),
        "{formatted}"
    );
    assert_eq!(format_source(&formatted), formatted);
}

#[test]
fn adjacent_right_shifts_remain_operators_after_layout() {
    let input = r#"@sv_attr("keep")
cell Shift(x:in UInt<max(1,8)>,s:in UInt<3>)->y:UInt<8>{
@sv_attr("keep") signal a:UInt<8>:=x>>s
y:=a>>>(s)
}"#;
    let formatted = format_source(input);
    assert!(
        formatted.contains(r#"@sv_attr("keep") signal a: UInt<8> := x >> s"#),
        "{formatted}"
    );
    assert!(formatted.contains("y := a >>> (s)"), "{formatted}");
    assert!(formatted.contains("UInt<max(1, 8)>"), "{formatted}");
    assert_eq!(format_source(&formatted), formatted);
    assert!(crate::SourceParser::new(&formatted).parse_file().is_ok());
}
