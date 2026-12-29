use super::{SYLC, Value, available, checked_rtl, failure, fs, import, run, success};

#[test]
fn real_ip_receives_mixed_direction_unpacked_dimensions_and_two_state_elements_in_lane_order() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    fs::write(dir.join("vendor.sv"), include_str!("array_vendor_test.sv")).unwrap();
    fs::write(dir.join("top.syl"), include_str!("array_top_test.syl")).unwrap();
    fs::write(dir.join("tb.sv"), include_str!("array_bench_test.sv")).unwrap();
    let args = [
        "import-sv",
        "vendor.sv",
        "--top",
        "Vendor",
        "--name",
        "ImportArray",
        "--out-dir",
        "gen",
    ];
    success(run(dir, SYLC, &args));
    let binding: Value =
        serde_json::from_slice(&fs::read(dir.join("gen/ImportArray.json")).unwrap()).unwrap();
    let ports = &binding["abi"]["ports"];
    assert_eq!(ports[0]["syl_type"], "[4] SInt<8>");
    assert_eq!(ports[0]["width"], 32);
    assert_eq!(ports[0]["unpacked"]["element_width"], 8);
    assert_eq!(ports[0]["unpacked"]["dimensions"][0]["left"], 3);
    assert_eq!(ports[0]["unpacked"]["dimensions"][0]["right"], 2);
    assert_eq!(ports[0]["unpacked"]["dimensions"][1]["left"], 1);
    assert_eq!(ports[0]["unpacked"]["dimensions"][1]["right"], 2);
    assert_eq!(
        ports[0]["unpacked"]["order"],
        "ascending_rightmost_fastest_lsb_first"
    );
    assert_eq!(ports[1]["unpacked"]["two_state"], false);
    assert_eq!(ports[2]["unpacked"]["two_state"], true);
    assert_eq!(ports[4]["syl_type"], "[2] SInt<32>");
    success(run(dir, SYLC, &["emit", "top.syl", "--out", "top.sv"]));
    checked_rtl(dir, &["vendor.sv", "gen/ImportArray.sv", "top.sv"]);

    let wrong_shape = include_str!("array_top_test.syl")
        .replace("samples: in [4] SInt<8>", "samples: in [2] SInt<16>");
    fs::write(dir.join("top.syl"), wrong_shape).unwrap();
    let rejected = run(dir, SYLC, &["check", "top.syl"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("type mismatch"));
}

#[test]
fn scalar_array_elements_stay_arrays_and_bidirectional_unpacked_ports_are_rejected() {
    if !available() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let dir = work.path();
    let vendor = dir.join("vendor.sv");
    fs::write(
        &vendor,
        "module Vendor(inout wire [7:0] pad [1:0]); endmodule",
    )
    .unwrap();
    failure(import(dir, &[]), "unsupported unpacked inout");
    fs::write(
        &vendor,
        "module Vendor(input logic a [0:0], output logic y [7:7]); assign y[7] = a[0]; endmodule",
    )
    .unwrap();
    failure(import(dir, &["--clock", "a"]), "one-bit unsigned input");
    success(import(dir, &[]));
    let source = fs::read_to_string(dir.join("generated/Bias.syl")).unwrap();
    assert!(source.contains("a: in [1] Bit"));
    assert!(source.contains("y: out [1] Bit"));
}
