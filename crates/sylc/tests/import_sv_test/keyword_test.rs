use super::{SYLC, Value, available, checked_rtl, fs, import, run, success};

#[test]
fn escaped_vendor_names_and_keyword_aliases_link_with_their_raw_abi() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(
        dir.join("vendor.sv"),
        r#"
        module \module #(parameter integer \parameter = 4) (
            input wire [\parameter -1:0] \input ,
            output wire [\parameter -1:0] \output
        );
            assign \output = ~\input ;
        endmodule
        "#,
    )
    .unwrap();
    fs::write(
        dir.join("top.syl"),
        r#"
        use generated.primitive.primitive
        cell Top(a: in UInt<7>, y: out UInt<7>) {
            let device = place primitive(always: a, wire: y)
        }
        "#,
    )
    .unwrap();
    fs::write(
        dir.join("tb.sv"),
        r#"
        module tb;
            reg [6:0] a;
            wire [6:0] y;
            Top dut(.a(a), .y(y));
            initial begin
                for (integer i = 0; i < 128; i = i + 1) begin
                    a = i[6:0];
                    #1;
                    if (y !== ~a) $fatal(1, "bad result for %0d", i);
                end
                $display("PASS");
                $finish;
            end
        endmodule
        "#,
    )
    .unwrap();
    let mut args = vec![
        "import-sv",
        "vendor.sv",
        "--top",
        "module",
        "--name",
        "primitive",
        "--out-dir",
        "generated",
        "--param",
        "parameter=7",
        "--port",
        "input=always",
        "--port",
        "output=wire",
    ];
    success(run(dir, SYLC, &args));
    args.push("--check");
    success(run(dir, SYLC, &args));
    let manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("generated/primitive.json")).unwrap()).unwrap();
    let abi = &manifest["abi"];
    assert_eq!(abi["module"], "module");
    assert_eq!(abi["cell"], "primitive");
    assert_eq!(abi["parameters"][0]["name"], "parameter");
    assert_eq!(abi["ports"][0]["sv_name"], "input");
    assert_eq!(abi["ports"][0]["syl_name"], "always");
    assert_eq!(abi["ports"][1]["width"], 7);
    let adapter = fs::read_to_string(dir.join("generated/primitive.sv")).unwrap();
    assert!(
        adapter.lines().all(|line| !line.ends_with(' ')),
        "{adapter}"
    );
    success(run(dir, SYLC, &["emit", "top.syl", "--out", "top.sv"]));
    checked_rtl(dir, &["vendor.sv", "generated/primitive.sv", "top.sv"]);
}

#[test]
fn unpacked_arrays_escape_aliases_in_every_lane_slice() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(dir.join("vendor.sv"), include_str!("array_vendor_test.sv")).unwrap();
    success(import(
        dir,
        &["--port", "samples=always", "--port", "result=wire"],
    ));
    let adapter = fs::read_to_string(dir.join("generated/Bias.sv")).unwrap();
    assert!(adapter.contains(r"\always [syl$i0 * 8 +: 8]"), "{adapter}");
    assert!(adapter.contains(r"\wire [syl$i1 * 8 +: 8]"), "{adapter}");
}
