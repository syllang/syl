use std::{fs, process::Command};

#[path = "support/packed_test.rs"]
mod packed;

#[test]
fn duplicate_fields_stop_check_emission_and_simulation_at_the_same_input() {
    let source = "bundle Pair { left: Bit, right: Bit }
        cell Build(a: in Bit, p: out Pair) {
            p := Pair { left: a, left: not a, right: 0 }
        }";
    let code = "E_MIDDLE_DUPLICATE_AGGREGATE_FIELD";
    packed::reject(source, code);
    let work = packed::simulation_dir::SimulationDir::new("duplicate_fields");
    fs::write(work.0.join("design.syl"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sylc"))
        .current_dir(&work.0)
        .args([
            "sim",
            "design.syl",
            "--top",
            "Build",
            "--diagnostics-format=json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    let errors = report["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{report}");
    let error = &errors[0];
    assert_eq!(error["code"], code);
    assert_eq!(
        error["location"]["byte_start"],
        source.find("left: not").unwrap()
    );
    assert_eq!(
        error["related"][0]["location"]["byte_start"],
        source.find("left: a").unwrap()
    );
}

#[test]
fn reordered_generic_fields_keep_their_packed_order_through_aliases_and_maps() {
    let source = r#"
        bundle Pair<T> { left:T, right:T }
        map pair<T>(x:T,y:T) -> Pair<T> = Pair<T> { right:y, left:x }
        cell Top(x:in UInt<3>, y:in UInt<3>, p:out Pair<UInt<3>>, q:out Pair<UInt<3>>, first:out UInt<3>) {
            let value = Pair<UInt<3>> { right:y, left:x }
            let alias = value
            p := alias
            q := pair<UInt<3>>(x,y)
            first := alias.left
        }
    "#;
    let steps: Vec<_> = (0..64)
        .map(|word| {
            serde_json::json!({
                "drive": {"x": word >> 3, "y": word & 7},
                "expect": {"p": word, "q": word, "first": word >> 3}
            })
        })
        .collect();
    packed::verify(
        source,
        &steps,
        r#"module bench;
        bit [2:0] x, y;
        wire [5:0] p, q;
        wire [2:0] first;
        Top dut(.*);
        initial begin
            for (int n=0; n<64; n++) begin
                {x,y}=n[5:0];
                #1;
                if (p !== {x,y} || q !== p || first !== x)
                    $fatal(1,"aggregate vector %0d",n);
            end
            $finish;
        end
    endmodule"#,
    );
}
