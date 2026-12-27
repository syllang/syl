#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn hardware_lets_keep_packed_layout_sign_and_literal_width() {
    let source = r#"
bundle Word<T> { tag:Bit, data:T, tail:UInt<2> }
map identity<T>(w:Word<T>) -> Word<T> = w
cell Relay<T>(x:in T, y:out T) {y:=x}
cell Fill<T>(y:out T) { let fill:T = zero() place Relay<T>(x:fill,y:y) }
cell Top(a:in [2] Word<SInt<5>>, i:in Bit,
    data:out SInt<8>, shifted:out SInt<5>, mapped:out SInt<8>,
    stored:out SInt<8>, pos:out SInt<8>, neg:out SInt<8>,
    zeros:out SInt<5>, high:out SInt<5>, cleared:out UInt<9>) {
    let lanes = a
    let lane = lanes[i]
    let copy = (lane)
    let item = copy.data
    data := resize<8>(item)
    shifted := item >> 1
    let echoed = identity<SInt<5>>(lane)
    let other = echoed.data
    mapped := resize<8>(other)
    mem slots:[2]Word<SInt<5>> = [0x0d,0xfb]
    let word = slots[i]
    let memory_data = word.data
    stored := resize<8>(memory_data)
    let positive:SInt<3> = 3
    let negative:SInt<3> = -2
    pos := resize<8>(positive)
    neg := resize<8>(negative)
    let clear:[2]Word<SInt<5>> = zero()
    zeros := clear[1].data
    let floating:Word<SInt<5>> = z()
    high := floating.data
    place Fill<UInt<9>>(y:cleared)
}
"#;
    let mut stimulus = Vec::new();
    for lane in 0..2 {
        for x in 0..32u32 {
            let lo = 0x81 | (x << 2);
            let hi = lo ^ 255;
            let payload = if lane == 0 { x } else { x ^ 31 };
            let signed = if payload & 16 == 0 {
                payload
            } else {
                payload | 224
            };
            let shifted = (payload >> 1) | (payload & 16);
            stimulus.push(serde_json::json!({
                "drive": {"a": (hi << 8) | lo, "i": lane},
                "expect": {
                    "data": signed, "shifted": shifted, "mapped": signed,
                    "stored": if lane == 0 {3} else {254}, "pos":3, "neg":254,
                    "zeros":0, "high":"zzzzz", "cleared":0
                }
            }));
        }
    }
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
        bit [15:0] a;
        bit i;
        wire [7:0] data, mapped, stored, pos, neg;
        wire [4:0] shifted, zeros, high;
        wire [8:0] cleared;
        Top dut(.*);
        initial begin
            for (int n = 0; n < 64; n++) begin
                i = n[5];
                a[7:0] = {1'b1, n[4:0], 2'b01};
                a[15:8] = ~a[7:0];
                #1;
                if (data !== (i ? {{3{a[14]}},a[14:10]} : {{3{a[6]}},a[6:2]}) ||
                    mapped !== data || shifted !== data[5:1] ||
                    stored !== (i ? 8'hfe : 8'd3) ||
                    pos !== 8'd3 || neg !== 8'hfe || zeros !== 0 ||
                    high !== 5'bzzzzz || cleared !== 0)
                    $fatal(1,"alias vector %0d",n);
            end
            $finish;
        end
    endmodule"#,
    );
}

#[test]
fn fills_are_sized_before_field_index_slice_and_part_selection() {
    let source = r#"
        bundle Packet { tag:Bit, data:UInt<3>, tail:UInt<2> }
        map explicit_fill() -> UInt<3> = z<Packet>().data
        map decode(p:[2] Packet) -> UInt<3> = p[1].data
        map clear() -> Packet = zero()
        map dynamic(i:UInt<2>) -> UInt<3> = zero<UInt<8>>()[i +: 3]
        cell Extract(p:in [2] Packet) -> y:UInt<3> { y:=p[1].data }
        cell Top(i:in Bit, j:in UInt<2>, direct:out UInt<3>, lane:out UInt<3>,
            named:out UInt<3>, mapped:out UInt<3>, returned:out UInt<3>,
            indexed:out UInt<3>, inlined:out UInt<3>, selected:out UInt<3>,
            ranged:out UInt<3>, shifted:out UInt<3>, single:out Bit) {
            direct := zero<Packet>().data
            lane := z<[2]Packet>()[i].data
            named := explicit_fill()
            mapped := decode(z())
            returned := clear().data
            indexed := dynamic(j)
            let value = inplace Extract(p:zero())
            inlined := value
            selected := (select { i=>z<Packet>(), default=>zero<Packet>() }).data
            ranged := zero<UInt<8>>()[5:3]
            shifted := z<UInt<8>>()[j +: 3]
            single := z<UInt<8>>()[7]
        }
    "#;
    let stimulus: Vec<_> = (0..4)
        .map(|j| {
            serde_json::json!({
                "drive":{"i":j&1, "j":j},
                "expect":{"direct":0, "lane":"zzz", "named":"zzz", "mapped":"zzz", "returned":0,
                    "indexed":0, "inlined":0, "selected": if j&1==1 {"zzz"} else {"000"},
                    "ranged":0, "shifted":"zzz", "single":"z"}
            })
        })
        .collect();
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
        bit i;
        bit [1:0] j;
        wire [2:0] direct,lane,named,mapped,returned,indexed,inlined,selected,ranged,shifted;
        wire single;
        Top dut(.*);
        initial begin
            for (int n=0; n<4; n++) begin
                i=n[0]; j=n[1:0]; #1;
                if (direct !== 0 || lane !== 3'bzzz || named !== 3'bzzz ||
                    mapped !== 3'bzzz || returned !== 0 || indexed !== 0 ||
                    inlined !== 0 || selected !== (i ? 3'bzzz : 3'b000) ||
                    ranged !== 0 || shifted !== 3'bzzz || single !== 1'bz)
                    $fatal(1,"incorrect fill projection");
            end
            $finish;
        end
    endmodule"#,
    );
}

#[test]
fn fill_indices_must_fit_the_declared_shape() {
    for expr in [
        "zero<[2]Packet>()[2].data",
        "z<[2]Packet>()[i].data",
        "decode(z())",
    ] {
        packed::reject(
            &format!(
                "bundle Packet {{flag:Bit, data:UInt<3>}}
             map decode(p:[2] Packet)->UInt<3> = p[2].data
             cell Top(i:in UInt<2>, y:out UInt<3>) {{y:={expr}}}"
            ),
            "index within bounds 0..2",
        );
    }
}
