mod support;

use support::MiddleCompiler;
use syl_emit::SystemVerilogBackend;
use syl_hw::ParametricHwDesign;
use syl_span::SourceId;
use syl_syntax::SourceParser;

struct TestCompiler {
    middle: MiddleCompiler,
    backend: SystemVerilogBackend,
}

impl TestCompiler {
    fn new() -> Self {
        Self {
            middle: MiddleCompiler::new(),
            backend: SystemVerilogBackend::new(),
        }
    }

    fn compile(&self, source: &str) -> Result<String, String> {
        let hwir = self.compile_hwir(&[source])?;
        self.backend.emit(&hwir).map_err(|err| err.to_string())
    }

    fn compile_sources_with_paths(
        &self,
        sources: &[(Vec<String>, &str)],
    ) -> Result<String, String> {
        let hwir = self.middle.compile_sources_with_paths(sources)?;
        self.backend.emit(&hwir).map_err(|err| err.to_string())
    }

    fn compile_hwir(&self, sources: &[&str]) -> Result<ParametricHwDesign, String> {
        let mut files = Vec::new();
        for (idx, source) in sources.iter().enumerate() {
            let file = SourceParser::new_in(source, SourceId::new(idx))
                .parse_file()
                .map_err(|errs| {
                    errs.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("\n")
                })?;
            files.push(file);
        }
        self.middle
            .compile_files(&files)
            .map_err(|err| err.to_string())
    }
}

#[test]
fn partial_view_instances_expose_only_their_declared_generic_array_fields() {
    let source = r#"
interface Flow<T> {
    data:T valid:Bit unused:Bit
    view read { in data in valid }
    view write { out data out valid }
    view data { in data }
    view good { in valid }
}
cell Copy<T>(s:in [2] Flow<T>.data) -> y:[2]T { y:=s.data }
cell Flag<T>(s:in [2] Flow<T>.good) -> f:[2]Bit { f:=s.valid }
cell Top(src:in [2] Flow<UInt<4>>.read, dst:out [2] Flow<UInt<4>>.write) {
    let data = place Copy<UInt<4>>(s:src)
    let valid = inplace Flag<UInt<4>>(s:src)
    dst.data:=data
    dst.valid:=valid
}
"#;
    let compiler = TestCompiler::new();
    let sv = compiler
        .compile(source)
        .expect("partial views may omit unused");
    assert!(sv.contains(".s_data(src_data)"), "{sv}");
    assert!(sv.contains("assign valid = src_valid;"), "{sv}");
    assert!(!sv.contains("_unused") && !sv.contains(".s_valid("), "{sv}");

    let typo = source.replace("out data out valid", "out data out valid out ghost");
    let error = compiler
        .compile(&typo)
        .expect_err("a declared pin cannot vanish");
    assert!(error.contains("ghost") && error.contains("Flow"), "{error}");
}

#[test]
fn producer_arrays_bind_to_matching_consumer_views() {
    let source = r#"
interface Lane<T> {
    data: T
    ready: Bit
    view source { out data in ready }
    view sink { in data out ready }
}
cell Producer(x: in [2] UInt<4>, r: out [2] Bit) -> lanes: [2] Lane<UInt<4>>.source {
    lanes.data := x
    r := lanes.ready
}
cell Consumer(lanes: in [2] Lane<UInt<4>>.sink, en: in [2] Bit) -> y: [2] UInt<4> {
    y := lanes.data
    lanes.ready := en
}
cell Top(x: in [2] UInt<4>, en: in [2] Bit, r: out [2] Bit) -> y: [2] UInt<4> {
    let streams = place Producer(x:x, r:r)
    let result = place Consumer(lanes:streams, en:en)
    y := result
}
"#;
    let compiler = TestCompiler::new();
    let sv = compiler.compile(source).expect("source feeds sink");
    assert!(sv.contains("streams_data"), "{sv}");
    assert!(sv.contains("streams_ready"), "{sv}");
    for incompatible in [
        "[3] Lane<UInt<4>>.sink",
        "[2] Lane<UInt<5>>.sink",
        "Lane<UInt<4>>.sink",
    ] {
        let source = source.replace("[2] Lane<UInt<4>>.sink", incompatible);
        let message = compiler
            .compile(&source)
            .expect_err("incompatible endpoint");
        assert!(message.contains("type mismatch"), "{message}");
    }
}

#[test]
fn flattens_array_view_connections() {
    let verilog = TestCompiler::new()
        .compile(
            r#"
interface Bus<T> {
    payload: T
    valid: Bit

    view source {
        out payload
        out valid
    }
}

cell Child<N: nat, W: nat>(bus: out [N] Bus<UInt<W>>.source) {
    bus.payload := zero()
    bus.valid := zero()
}

cell Top<N: nat, W: nat>(bus: out [N] Bus<UInt<W>>.source) {
    let child = inplace Child<N, W>(
        bus: bus,
    )
}
"#,
        )
        .expect("array view formal and actual should flatten consistently");

    // With inplace expansion, the child cell's body is flattened into the parent.
    // No instance-level port connections exist; the assignments appear directly.
    assert!(verilog.contains("bus_payload"));
    assert!(verilog.contains("bus_valid"));
}

#[test]
fn local_interface_signal_declares_view_field_nets() {
    let verilog = TestCompiler::new()
        .compile(
            r#"
interface Stream<T> {
    payload: T
    valid: Bit
    ready: Bit

    view source {
        out payload
        out valid
        in ready
    }
}

cell Top(y: out Bit) {
    signal tmp: Stream<Bit>.source
    tmp.payload := 0
    tmp.valid := 1
    y := tmp.valid
}
"#,
        )
        .expect("local interface signals must lower into field-level nets");

    assert!(verilog.contains("wire tmp_payload;"));
    assert!(verilog.contains("wire tmp_valid;"));
    assert!(verilog.contains("wire tmp_ready;"));
    assert!(!verilog.contains("wire tmp;"));
    assert!(verilog.contains("assign tmp_valid = 1;"));
    assert!(verilog.contains("assign y = tmp_valid;"));
}

#[test]
fn substitutes_interface_array_len_generics() {
    let verilog = TestCompiler::new()
        .compile(
            r#"
interface VecIface<N: nat, T> {
    payload: [N] T

    view source {
        out payload
    }
}

cell Top<W: nat>(bus: out VecIface<4, UInt<W>>.source) {
    bus.payload := zero()
}
"#,
        )
        .expect("interface field array length should use actual generic");

    assert!(verilog.contains("output [((4)*(W))-1:0] bus_payload"));
    assert!(!verilog.contains("((N)*(W))"));
}

#[test]
fn lowers_nested_generic_maps_before_verilog() {
    let verilog = TestCompiler::new()
        .compile(
            r#"
bundle Pair<W: nat> {
    hi: UInt<W>,
    lo: UInt<W>,
}

map make_pair<W: nat>(value: UInt<W>) -> Pair<W> =
    Pair<W> {
        hi: value,
        lo: 0,
    }

map high<W: nat>(pair: Pair<W>) -> UInt<W> =
    pair.hi

map high_from_value<W: nat>(value: UInt<W>) -> UInt<W> =
    high<W>(make_pair<W>(value))

cell Top<W: nat>(
    value: in UInt<W>,
    y: out UInt<W>,
) {
    y := high_from_value<W>(value)
}
"#,
        )
        .expect("nested generic map calls must lower through middle Map IR before SV emission");

    assert!(verilog.contains("{value, (W)'(0)}"));
    assert!(!verilog.contains("high_from_value"));
    assert!(!verilog.contains("make_pair"));
}

#[test]
fn inline_cell_reg_width_uses_callsite_bundle_actual_scope() {
    let lib = r#"
interface Stream<T> {
    payload: T
    valid: Bit
    ready: Bit

    view source {
        out payload
        out valid
        in ready
    }

    view sink {
        in payload
        in valid
        out ready
    }
}

cell hold<T, D: Domain>(
    clk: in Clock<D>,
    rst: in Reset<D>,
    up: in Stream<T>.sink,
) -> down: Stream<T>.source {
    reg data: T reset(rst, zero<T>())

    down.valid := up.valid
    down.payload := data
    up.ready := down.ready
    next data := up.payload
}
"#;
    let app = r#"
use lib.stream.Stream
use lib.stream.hold

bundle Word<W: nat> {
    data: UInt<W>,
    last: Bit,
}

cell Top<W: nat, D: Domain>(
    clk: in Clock<D>,
    rst: in Reset<D>,
    up: in Stream<Word<W>>.sink,
    down: out Stream<Word<W>>.source,
) {
    let held = inplace hold<Word<W>, D>(
        clk: clk,
        rst: rst,
        up: up,
    )

    down.valid := held.valid
    down.payload := held.payload
    held.ready := down.ready
}
"#;

    let verilog = TestCompiler::new()
        .compile_sources_with_paths(&[
            (vec!["lib".to_string(), "stream".to_string()], lib),
            (vec!["app".to_string(), "top".to_string()], app),
        ])
        .expect("inline cell generic bundle actual should keep callsite type resolution");

    assert!(
        verilog.contains("reg [(W + 1)-1:0] held_data;"),
        "{verilog}"
    );
    assert!(!verilog.contains("reg held_data;"));
}

#[test]
fn inline_cell_accepts_mixed_named_and_positional_arguments() {
    TestCompiler::new()
        .compile(
            r#"
cell Mix(a: in Bit, b: in Bit, c: in Bit) -> y: Bit {
    y := a
}

cell Top(x: in Bit, y: out Bit) {
    let mixed = inplace Mix(c: x, x, b: x)
    y := mixed
}
"#,
        )
        .expect("inline cell argument binding must handle mixed named and positional forms");
}

#[test]
fn module_generic_defaults_resolve_owner_consts() {
    let verilog = TestCompiler::new()
        .compile(
            r#"
const DEFAULT_W: nat = 7

cell Top<
    W: nat = DEFAULT_W,
>(
    y: out UInt<W>,
) {
    y := 0
}
"#,
        )
        .expect("module generic defaults should lower in owner scope");

    assert!(verilog.contains("parameter W = 7"));
    assert!(!verilog.contains("DEFAULT_W"));
}

#[test]
fn param_dependent_clog2_lowers_to_system_function() {
    let verilog = TestCompiler::new()
        .compile(
            r#"
fn clog2(x: nat) -> nat {
    var n: nat = 0
    var p: nat = 1

    while p < x {
        p = p << 1
        n = n + 1
    }

    return n
}

cell Top<W: nat>(y: out Bit) {
    const IDX_W: nat = clog2(W)

    if IDX_W == 0 {
        y := 0
    } else {
        y := 1
    }
}
"#,
        )
        .expect("param-dependent clog2 must lower to valid SystemVerilog");

    assert!(verilog.contains("localparam IDX_W = $clog2(W);"));
    assert!(!verilog.contains("IDX_W = clog2(W);"));
}

#[test]
fn imported_bundle_fields_resolve_in_the_declaring_package() {
    let lib = r#"
enum Code: UInt<3> { Ok = 0, Err = 1 }
@layout(packed) bundle Fault { code: Code, address: UInt<32>, }
"#;
    for shadow in ["", "enum Code: UInt<7> { Other = 0 }"] {
        let top = format!("use types.Fault\n{shadow}\ncell Top(x:in Fault) -> y:Fault {{ y:=x }}");
        let sv = TestCompiler::new()
            .compile_sources_with_paths(&[(vec!["types".into()], lib), (vec!["top".into()], &top)])
            .expect("a field type is private to its bundle's declaration");
        assert!(sv.contains("input [(3 + 32)-1:0] x"), "{sv}");
        assert!(sv.contains("output [(3 + 32)-1:0] y"), "{sv}");
        assert!(!sv.contains("Code_WIDTH"), "{sv}");
    }
}

#[test]
fn returned_interface_uses_the_callees_type_without_a_caller_import() {
    let types = r#"
// The formal T must shadow this nominal type.
enum T: UInt<4> { Other = 0 }
interface Link<T> {
    value: T
    ready: Bit
    view source { out value in ready }
    view sink { in value out ready }
}
"#;
    let lib = r#"
use types.Link
cell Send(x: in UInt<8>, r: out Bit) -> stream: Link<UInt<8>>.source {
    stream.value := x
    r := stream.ready
}
cell Receive(stream: in Link<UInt<8>>.sink, en: in Bit) -> y: UInt<8> {
    y := stream.value
    stream.ready := en
}
"#;
    let top = r#"
use lib.Send
use lib.Receive
cell Top(x: in UInt<8>, en: in Bit, r: out Bit) -> y: UInt<8> {
    let path = place Send(x:x, r:r)
    let result = place Receive(stream:path, en:en)
    y := result
}
"#;
    let sv = TestCompiler::new()
        .compile_sources_with_paths(&[
            (vec!["types".into()], types),
            (vec!["lib".into()], lib),
            (vec!["top".into()], top),
        ])
        .expect("the caller only needs to import the cells");
    assert!(sv.contains("wire [7:0] path_value;"), "{sv}");
    assert!(sv.contains("wire path_ready;"), "{sv}");
}

#[test]
fn packed_widths_follow_type_origins_through_imports_and_inplace() {
    let sv = TestCompiler::new()
        .compile_sources_with_paths(&[
            (
                vec!["types".into()],
                r#"
                const WIDTH:nat = 8
                bundle Inner { flag:Bit, data:UInt<WIDTH> }
                enum Mode:Bits<3> { Idle, Busy, Done }
                bundle Packet { mode:Mode, payload:Inner }
                interface Channel<T> { data:Packet view tap { in data } }
            "#,
            ),
            (
                vec!["relay".into()],
                r#"
                bundle U { other: Bit }
                cell Echo<T>(x:in T) -> y:T {
                    signal temp:T := x
                    y := temp
                }
                cell Relay<U>(x:in U) -> y:U {
                    let result = inplace Echo<U>(x:x)
                    y := result
                }
            "#,
            ),
            (
                vec!["top".into()],
                r#"
                use types.Packet
                use types.Channel
                use relay.Relay
                const WIDTH:nat = 2
                bundle Inner { wrong:Bit }
                cell Top(p:in Channel<Bit>.tap) -> y:Packet {
                    let q = place Relay<Packet>(x:p.data)
                    let r = inplace Relay<Packet>(x:q)
                    y := r
                }
            "#,
            ),
        ])
        .unwrap();
    let (_, relay) = sv.split_once("module Relay").unwrap();
    let (relay, top) = relay.split_once("module Top").unwrap();
    assert!(relay.contains("[(U_WIDTH)-1:0] result_temp"), "{sv}");
    for name in ["p_data", "y", "q", "r", "r_result", "r_result_temp"] {
        assert!(top.contains(&format!("[(3 + 1 + 8)-1:0] {name}")), "{sv}");
    }
    assert!(top.contains(".U_WIDTH(3 + 1 + 8)"), "{sv}");
    assert!(!top.contains("T_WIDTH"), "{sv}");
}

#[test]
fn grouped_and_inline_view_arguments_keep_the_selected_array_lane() {
    let sv = TestCompiler::new()
        .compile(
            r#"
interface Lane<T> {
    data: T
    valid: Bit
    view read { in data in valid }
}
cell Read(s:in Lane<UInt<9>>.read, y: out UInt<9>, v:out Bit) {
    y := s.data
    v := s.valid
}
cell Relay(l:in Lane<UInt<9>>.read, y:out UInt<9>, v:out Bit) {
    place Read(s:l, y:y, v:v)
}
cell Top(bus:in [3] Lane<UInt<9>>.read, a:out UInt<9>, b:out UInt<9>, c:out UInt<9>, av:out Bit, bv:out Bit, cv:out Bit) {
    place Read(s:(bus[0]), y:a, v:av)
    inplace Read(s:(bus)[1], y:b, v:bv)
    inplace Relay(l:((bus)[2]), y:c, v:cv)
}
"#,
        )
        .expect("grouped, inlined, and forwarded view lanes must flatten identically");
    let top = sv.split("module Top").nth(1).expect("top module");
    for i in 0..3 {
        assert!(top.contains(&format!("bus_data[{i}*(9) +: (9)]")), "{sv}");
        assert!(top.contains(&format!("bus_valid[{i}]")), "{sv}");
    }
}

#[test]
fn map_calls_preserve_checked_receiver_and_argument_binding_order() {
    let sv = TestCompiler::new()
        .compile(
            r#"
interface Lane<T> {
    data: T
    valid: Bit
    view read { in data in valid }
}
map valid<T>(this s: Lane<T>.read) -> Bit = s.valid
map forwarded<T>(this s: Lane<T>.read) -> Bit = s.valid()
map first(a: Bit, b: Bit) -> Bit = a
map nested(x: Bit, y: Bit) -> Bit = first(b: y, x)
cell Relay(s: in Lane<Bit>.read, y: out Bit) { y := s.forwarded() }
cell Top(bus: in [2] Lane<Bit>.read, x: in Bit, y: in Bit, a:out Bit, b:out Bit, c:out Bit, d:out Bit) {
    inplace Relay(s:bus[0], y:a)
    b := bus[1].valid()
    c := first(b:y, x)
    d := nested(y:y, x)
}
"#,
        )
        .expect("nested receiver calls must keep their exact argument wires");
    let top = sv.split("module Top").nth(1).expect("top module");
    for expected in ["a = bus_valid[0]", "b = bus_valid[1]", "c = x", "d = x"] {
        assert!(top.contains(expected), "{sv}");
    }
}

#[test]
fn lowering_uses_the_visible_extension_method_for_the_checked_view() {
    let sv = TestCompiler::new()
        .compile_sources_with_paths(&[
            (
                vec!["bus".into()],
                r#"
                interface Lane<T> {
                    data:T ready:Bit
                    view sink { in data out ready }
                    view read { in data in ready }
                }
                "#,
            ),
            (
                vec!["hidden".into()],
                "use bus.Lane\nmap probe(this s:Lane<Bit>.read) -> Bit = s.ready",
            ),
            (
                vec!["app".into()],
                r#"
                use bus.Lane
                map probe(this s:Lane<Bit>.sink) -> Bit = s.data
                cell Top(s:in Lane<Bit>.sink, y:out Bit) {
                    s.ready := 1
                    y := s.probe()
                }
                "#,
            ),
        ])
        .expect("hidden same-named method cannot replace the checked method");
    assert!(sv.contains("assign y = s_data;"), "{sv}");
}
