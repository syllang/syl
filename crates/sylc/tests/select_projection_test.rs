#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn projections_of_selected_arrays_match_indexing_each_branch() {
    let source = r#"
        bundle Packet { flag:Bit, data:UInt<3> }
        map pick(a:[2]UInt<4>, b:[2]UInt<4>, s:Bit, i:Bit) -> UInt<4> =
            (select {s=>a, default=>b})[i]
        map choose<T>(a:[2]T, b:[2]T, s:Bit) -> [2]T = select {s=>a, default=>b}
        cell Copy(x:in UInt<4>, y:out UInt<4>) {y:=x}
        cell Top(a:in [2]UInt<4>, b:in [2]UInt<4>, p:in [2]Packet, q:in [2]Packet,
                 s:in Bit, i:in Bit, k:in UInt<2>, direct:out UInt<4>, aliased:out UInt<4>,
                 mapped:out UInt<4>, returned:out UInt<4>, placed:out UInt<4>,
                 inlined:out UInt<4>, cleared:out UInt<4>, data:out UInt<3>,
                 chosen_bit:out Bit, computed:out Bit) {
            let lanes = select {s=>a, default=>b}
            direct := (select {s=>a, default=>b})[i]
            aliased := lanes[i]
            mapped := pick(a,b,s,i)
            returned := choose<UInt<4>>(a,b,s)[i]
            place Copy(x:(select {s=>a, default=>b})[i], y:placed)
            inplace Copy(x:(select {s=>a, default=>b})[i], y:inlined)
            cleared := (select {s=>a, default=>zero()})[i]
            data := (select {s=>p, default=>q})[i].data
            chosen_bit := (select {s=>a, default=>b})[i][k]
            computed := (select {s=>a[i] xor b[i], default=>a[i] and b[i]})[k]
        }
    "#;
    let mut stimulus = Vec::new();
    for n in 0..256u32 {
        let a = (n * 131 + 29) & 255;
        let b = (n * 113 + 73) & 255;
        let p = (n * 37 + 23) & 255;
        let q = (n * 67 + 19) & 255;
        let s = n & 1;
        let i = (n >> 1) & 1;
        let k = (n >> 2) & 3;
        let word = ((if s == 1 { a } else { b }) >> (4 * i)) & 15;
        let data = ((if s == 1 { p } else { q }) >> (4 * i)) & 7;
        let bits = if s == 1 { a ^ b } else { a & b };
        stimulus.push(serde_json::json!({
            "drive":{"a":a, "b":b, "p":p, "q":q, "s":s, "i":i, "k":k},
            "expect":{"direct":word, "aliased":word, "mapped":word, "returned":word,
                "placed":word, "inlined":word, "cleared":if s==1 {word} else {0},
                "data":data, "chosen_bit":(word>>k)&1, "computed":(bits>>(4*i+k))&1}
        }));
    }
    stimulus.push(serde_json::json!({
        "drive":{"a":"0x1z1010","b":"00111110","p":"0x0z1100","q":"00110111","s":1,"i":1,"k":1},
        "expect":{"direct":"0x1z","aliased":"0x1z","mapped":"0x1z","returned":"0x1z",
            "placed":"0x1z","inlined":"0x1z","cleared":"0x1z","data":"x0z","chosen_bit":1,"computed":0}
    }));
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            reg [7:0] a, b, p, q;
            reg s, i;
            reg [1:0] k;
            wire [3:0] direct, aliased, mapped, returned, placed, inlined, cleared;
            wire [2:0] data;
            wire chosen_bit, computed;
            Top dut(.*);
            wire [3:0] expected = s ? a[4*i +: 4] : b[4*i +: 4];
            wire [2:0] payload = s ? p[4*i +: 3] : q[4*i +: 3];
            wire [7:0] bits = s ? (a^b) : (a&b);
            task check;
                begin
                    #1;
                    if (direct !== expected || aliased !== expected || mapped !== expected ||
                        returned !== expected || placed !== expected || inlined !== expected ||
                        cleared !== (s ? expected : 4'h0) || data !== payload ||
                        chosen_bit !== expected[k] || computed !== bits[{i,k}])
                        $fatal(1,"select projection for a=%b b=%b s=%b i=%b k=%b",a,b,s,i,k);
                end
            endtask
            initial begin
                for (int n=0; n<256; n++) begin
                    a=n*131+29; b=n*113+73; p=n*37+23; q=n*67+19;
                    s=n[0]; i=n[1]; k=n[3:2]; check();
                end
                a=8'b0x1z1010; b=8'b00111110; p=8'b0x0z1100; q=8'b00110111;
                s=1; i=1; k=1; check();
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn only_bit_zero_exists_in_a_single_bit_element() {
    let stimulus: Vec<_> = (0..64u32)
        .map(|n| {
            let a = n & 3;
            let b = (n >> 2) & 3;
            let s = (n >> 4) & 1;
            let i = n >> 5;
            let chosen = ((if s == 1 { a } else { b }) >> i) & 1;
            serde_json::json!({
                "drive":{"a":a, "b":b, "s":s, "i":i},
                "expect":{"direct":(a>>i)&1, "selected":chosen, "scalar":chosen}
            })
        })
        .collect();
    packed::verify(
        "cell Top(a:in [2]UInt<1>, b:in [2]UInt<1>, s:in Bit, i:in Bit,
                  direct:out Bit, selected:out Bit, scalar:out Bit) {
             direct:=a[i][0]
             selected:=(select{s=>a, default=>b})[i][0]
             scalar:=(select{s=>a[i], default=>b[i]})[0]
         }",
        &stimulus,
        r#"module bench;
            bit [1:0] a, b;
            bit s, i;
            wire direct, selected, scalar;
            Top dut(.*);
            initial begin
                for (int n=0; n<64; n++) begin
                    {i,s,b,a}=n[5:0]; #1;
                    if (direct !== a[i] || selected !== (s ? a[i] : b[i]) || scalar !== selected)
                        $fatal(1,"wrong one-bit element for vector %0d",n);
                end
                $finish;
            end
        endmodule"#,
    );
    for indices in ["[i][1]", "[i][s]", "[2][0]"] {
        packed::reject(
            &format!(
                "cell Top(a:in [2]UInt<1>,b:in [2]UInt<1>,s:in Bit,i:in Bit,y:out Bit) {{
                         y:=(select{{s=>a,default=>b}}){indices}
                     }}"
            ),
            "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
        );
    }
}

#[test]
fn a_memory_address_selects_an_entire_index_word() {
    let stimulus: Vec<_> = (0..64u32)
        .map(|n| {
            let a = n >> 2;
            let b = (n*3+1)&15;
            let i = n&1;
            let s = (n>>1)&1;
            let index = if i==1 {3} else {1};
            let selected = ((if s==1 {a} else {b}) >> index)&1;
            let computed = ((if s==1 {a^b} else {a&b}) >> index)&1;
            serde_json::json!({
                "drive":{"a":a,"b":b,"i":i,"s":s},
                "expect":{"direct":(a>>index)&1, "selected":selected, "computed":computed, "placed":selected}
            })
        })
        .collect();
    packed::verify(
        r#"
            cell Copy(x:in Bit, y:out Bit) { y:=x }
            cell Top(a:in UInt<4>, b:in UInt<4>, s:in Bit, i:in Bit,
                     direct:out Bit, selected:out Bit, computed:out Bit, placed:out Bit) {
                mem addresses:[2]UInt<2> = [1,3]
                let addr = addresses[i]
                direct := a[addresses[i]]
                selected := (select {s=>a, default=>b})[addr]
                computed := (select {s=>a xor b, default=>a and b})[addresses[i]]
                place Copy(x:(select {s=>a, default=>b})[addresses[i]], y:placed)
            }
        "#,
        &stimulus,
        r#"module bench;
            bit [3:0] a, b;
            bit s, i;
            wire direct, selected, computed, placed;
            Top dut(.*);
            wire [1:0] addr = i ? 2'd3 : 2'd1;
            wire [3:0] bits = s ? (a^b) : (a&b);
            initial begin
                for (int n=0; n<64; n++) begin
                    a=n[5:2]; b=n*3+1; i=n[0]; s=n[1]; #1;
                    if (direct !== a[addr] || selected !== (s ? a[addr] : b[addr]) ||
                        computed !== bits[addr] || placed !== selected)
                        $fatal(1,"wrong memory selector for vector %0d",n);
                end
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn every_selected_index_must_fit_even_without_a_direct_signal_name() {
    for body in [
        "y:=(select{s=>a,default=>b})[2]",
        "y:=(select{s=>a,default=>b})[j]",
        "let v=select{s=>a,default=>b} y:=v[j]",
        "y:=pick(a,b,s,j)",
        "y:=choose(a,b,s)[j]",
        "place Copy(x:(select{s=>a,default=>b})[j],y:y)",
        "inplace Copy(x:(select{s=>a,default=>b})[j],y:y)",
    ] {
        packed::reject(
            &format!("map pick(a:[2]UInt<4>,b:[2]UInt<4>,s:Bit,j:UInt<2>)->UInt<4> =
                         (select{{s=>a,default=>b}})[j]
                     map choose(a:[2]UInt<4>,b:[2]UInt<4>,s:Bit)->[2]UInt<4> =
                         select{{s=>a,default=>b}}
                     cell Copy(x:in UInt<4>, y:out UInt<4>) {{y:=x}}
                     cell Top(a:in [2]UInt<4>,b:in [2]UInt<4>,s:in Bit,j:in UInt<2>,y:out UInt<4>) {{
                         {body}
                     }}"),
            "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
        );
    }
    for operand in [
        "a",
        "(select{s=>a,default=>b})",
        "(select{s=>a+b,default=>a-b})",
    ] {
        packed::reject(
            &format!(
                "cell Top(a:in UInt<4>,b:in UInt<4>,s:in Bit,i:in Bit,y:out Bit) {{
                         mem addresses:[2]UInt<3> = [1,5]
                         y:={operand}[addresses[i]]
                     }}"
            ),
            if operand.contains('+') {
                "index within bounds 0..4"
            } else {
                "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS"
            },
        );
    }
}
