use super::*;

const GUARDED: &str = r#"
cell Guard<K:nat=1>(x:in UInt<K>) -> y:UInt<K> {
    if K < 2 { compile_error("need K >= 2") }
    y := not x
}
cell Wrap<K:nat=1>(x:in UInt<K>) -> y:UInt<K> {
    let r = place Guard<K>(x:x)
    y := r
}
cell Top<WIDTH:nat=8>(x:in UInt<WIDTH>) -> y:UInt<WIDTH> {
    let r = place Wrap<WIDTH>(x:x)
    y := r
}
"#;

fn replay(project: &TestProject, proof: &str) {
    success(
        &Command::new("yosys")
            .current_dir(project.0.join("build"))
            .env("TMPDIR", ".")
            .args(["-q", "-s", "synth.ys", "-p", proof])
            .output()
            .unwrap(),
    );
}

#[test]
fn only_selected_top_and_child_parameters_elaborate_their_guards() {
    if !available("yosys", "-V") {
        return;
    }
    let p = TestProject::new();
    p.write("top.syl", GUARDED);
    for (top, args, width) in [
        ("Top", &[][..], 8),
        ("Wrap", &["--param", "K=9"][..], 9),
        ("Guard", &["--param", "K=7"][..], 7),
    ] {
        let mut cmd = vec!["synth", "top.syl", "--top", top, "--json"];
        cmd.extend_from_slice(args);
        let result = summary(&p.run("", &cmd));
        assert_eq!(
            result["synthesis"]["port_widths"],
            json!({"x": width, "y": width})
        );
        // Keep the reusable module and its guard in the published filelist.
        let guard = fs::read_to_string(p.0.join("build/Guard.sv")).unwrap();
        assert!(guard.contains("need K >= 2"));
        let inverted = !18u32 & ((1 << width) - 1);
        replay(&p, &format!("sat -verify -set x 18 -prove y {inverted}"));
    }
}

#[test]
fn invalid_defaults_and_selected_overrides_still_fail_before_yosys() {
    let p = TestProject::new();
    p.write("top.syl", GUARDED);
    for (top, args) in [("Guard", &[][..]), ("Top", &["--param", "WIDTH=1"][..])] {
        let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
            .current_dir(&p.0)
            .env("PATH", &p.0)
            .args([
                "synth",
                "top.syl",
                "--top",
                top,
                "--diagnostics-format",
                "json",
            ])
            .args(args)
            .output()
            .unwrap();
        failure(&output);
        let diagnostics = report(&output);
        let error = &diagnostics["diagnostics"][0];
        assert_eq!(error["code"], "E_SYNTH");
        assert!(error["message"].as_str().unwrap().contains("need K >= 2"));
        assert!(!p.0.join("build").exists());
    }
}

#[test]
fn recursive_instances_apply_each_level_of_the_selected_hierarchy() {
    if !available("yosys", "-V") {
        return;
    }
    let p = TestProject::new();
    p.write(
        "repeat.syl",
        r#"cell Repeat<N:nat=0>(x:in Bit) -> y:Bit {
            if N == 0 { compile_error("positive only") }
            if N <= 1 { y := not x } else {
                const NEXT:nat=N-1
                let v = place Repeat<NEXT>(x:x)
                y := not v
            }
        }"#,
    );
    for (param, y) in [("N=3", 1), ("N=4", 0)] {
        success(&p.run(
            "",
            &["synth", "repeat.syl", "--top", "Repeat", "--param", param],
        ));
        replay(&p, &format!("sat -verify -set x 0 -prove y {y}"));
    }
}

#[test]
fn imported_rtl_elaborates_only_reachable_instances_and_keeps_tool_errors() {
    if !available("yosys", "-V") || !available("verilator", "--version") {
        return;
    }
    let p = TestProject::new();
    p.write(
        "vendor.sv",
        r#"module Unused(input a, output y);
               initial $error("unreachable model");
               assign y = a;
           endmodule
           module Vendor #(parameter int W = 1)(input [W-1:0] x, output [W-1:0] y);
               `ifdef SYNTHESIS
               if (W != 8) begin : unsupported
                   MissingPrimitive unsupported_width();
               end
               `endif
               assign y = ~x;
           endmodule"#,
    );
    for width in [8, 7] {
        success(&p.run(
            "",
            &[
                "import-sv",
                "vendor.sv",
                "--top",
                "Vendor",
                "--param",
                &format!("W={width}"),
                "--name",
                "Invert",
                "--out-dir",
                "generated",
            ],
        ));
        p.write(
            "top.syl",
            &format!(
                "use generated.Invert.Invert\ncell Top(x:in UInt<{width}>, y:out UInt<{width}>) {{
                    place Invert(x:x,y:y)
                }}"
            ),
        );
        let output = p.run(
            "",
            &[
                "synth",
                "top.syl",
                "--top",
                "Top",
                "--binding",
                "generated/Invert.json",
                "--diagnostics-format",
                "json",
            ],
        );
        if width == 8 {
            success(&output);
        } else {
            failure(&output);
            let diagnostics = report(&output);
            let error = &diagnostics["diagnostics"][0];
            assert_eq!(error["code"], "E_TOOL");
            assert!(
                error["message"]
                    .as_str()
                    .unwrap()
                    .contains("MissingPrimitive")
            );
        }
        // A rejected variant must not replace the previous usable bundle.
        replay(&p, "sat -verify -set x 18 -prove y 237");
    }
}
