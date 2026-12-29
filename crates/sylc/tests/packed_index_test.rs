#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn dynamic_rows_words_and_bits_keep_their_individual_widths() {
    let source = r#"
        map pick(a:[2][2]UInt<4>,row:Bit,col:Bit,k:UInt<2>) -> Bit = a[row][col][k]
        cell Read(a:in UInt<4>, k:in UInt<2>, y:out Bit) { y:=a[k] }
        cell Top(a:in [2][2]UInt<4>, b:in [2][2]Bit, row:in Bit, col:in Bit, k:in UInt<2>,
            word:out UInt<4>, top_bits:out UInt<2>, single:out Bit, direct:out Bit,
            aliased:out Bit, mapped:out Bit, placed:out Bit, inlined:out Bit) {
            let line = a[row]
            let lane = line[col]
            word := lane
            top_bits := lane[3:2]
            single := b[row][col]
            direct := a[row][col][k]
            aliased := lane[k]
            mapped := pick(a,row,col,k)
            place Read(a:a[row][col],k:k,y:placed)
            inplace Read(a:a[row][col],k:k,y:inlined)
        }
    "#;
    let mut stimulus = Vec::new();
    for n in 0..256u32 {
        let row = n & 1;
        let col = (n >> 1) & 1;
        let k = (n >> 2) & 3;
        let a = (n * 0xb94d + 0x24f7) & 0xffff;
        let b = (n >> 4) & 15;
        let offset = 2 * row + col;
        let lane = (a >> (4 * offset)) & 15;
        let bit = (lane >> k) & 1;
        stimulus.push(serde_json::json!({
            "drive": {"a":a, "b":b, "row":row, "col":col, "k":k},
            "expect": {"word":lane, "top_bits":lane>>2, "single":(b>>offset)&1,
                "direct":bit, "aliased":bit, "mapped":bit, "placed":bit, "inlined":bit}
        }));
    }
    stimulus.push(serde_json::json!({
        "drive": {"a":"x0z11001z1110x10", "b":"x001", "row":1, "col":1, "k":1},
        "expect": {"word":"x0z1", "top_bits":"x0", "single":"x",
            "direct":"z", "aliased":"z", "mapped":"z", "placed":"z", "inlined":"z"}
    }));
    packed::verify(
        source,
        &stimulus,
        r#"module bench;
            reg [15:0] a;
            reg [3:0] b;
            reg row, col;
            reg [1:0] k;
            wire [3:0] word;
            wire [1:0] top_bits;
            wire single, direct, aliased, mapped, placed, inlined;
            Top dut(.*);
            wire [3:0] expected = a[{row,col,2'b00} +: 4];
            task check;
                begin
                    #1;
                    if (word !== expected || top_bits !== expected[3:2] ||
                        single !== b[{row,col}] || direct !== expected[k] ||
                        aliased !== direct || mapped !== direct ||
                        placed !== direct || inlined !== direct)
                        $fatal(1,"wrong lane for a=%b b=%b row=%b col=%b k=%b",a,b,row,col,k);
                end
            endtask
            initial begin
                for (int n=0; n<256; n++) begin
                    a=n*16'hb94d+16'h24f7; b=n[7:4]; row=n[0]; col=n[1]; k=n[3:2];
                    check();
                end
                a=16'bx0z11001z1110x10; b=4'bx001; row=1; col=1; k=1;
                check();
                $finish;
            end
        endmodule"#,
    );
}

#[test]
fn secondary_indices_cannot_reach_a_neighboring_lane() {
    for body in [
        "y:=a[i][4]",
        "y:=a[i][j]",
        "y:=pick(a,i,j)",
        "place Read(a:a[i][j],y:y)",
        "inplace Read(a:a[i][j],y:y)",
    ] {
        packed::reject(
            &format!(
                "map pick(a:[2]UInt<4>,i:Bit,j:UInt<3>) -> Bit = a[i][j]
                 cell Read(a:in Bit, y:out Bit) {{y:=a}}
                 cell Top(a:in [2]UInt<4>, i:in Bit, j:in UInt<3>, y:out Bit) {{ {body} }}"
            ),
            "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
        );
    }
    for body in [
        "q[i][4]:=0",
        "q[i][j]:=0",
        "place Write(q:q[i][j])",
        "inplace Write(q:q[i][j])",
    ] {
        packed::reject(
            &format!(
                "cell Write(q:out Bit) {{q:=0}}
                 cell Top(q:inout [2]UInt<4>, i:in Bit, j:in UInt<3>) {{ {body} }}"
            ),
            "E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS",
        );
    }
}
