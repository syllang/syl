use super::*;

fn series(chain: &str, count: usize, mode: &str) -> String {
    let mut params = "W0:nat".to_string();
    for i in 1..=count {
        let previous = format!("W{}", i - 1);
        let next = chain.replace("PREV", &previous);
        params.push_str(&format!(",W{i}:nat={next}"));
    }
    // The first user-declared parameter intentionally collides with a generated name.
    format!(
        "cell Size<{params},OUT:nat=max(1,clog2(W{count}))>()->q:UInt<OUT>{{q:=not zero<UInt<OUT>>()}}
         cell Top<syl_param_W1_0:nat=1>()->z:UInt<64>{{let v={mode} Size<syl_param_W1_0>() z:=resize<64>(v)}}"
    )
}

#[test]
fn dependent_defaults_share_intermediate_values_for_wires_and_inline_bodies() {
    for mode in ["place", "inplace"] {
        for (chain, depth) in [
            ("max(PREV,PREV)", 24),
            ("PREV+PREV", 24),
            ("max(1,clog2(PREV))", 48),
        ] {
            let src = series(chain, depth, mode);
            let design = MiddleCompiler::new().compile_sources(&[&src]).unwrap();
            let sv = SystemVerilogBackend::new().emit(&design).unwrap();
            assert!(
                sv.len() < depth * 1024,
                "expanded {} bytes for {depth} defaults",
                sv.len()
            );
            for n in [1u64, 3, 17] {
                let vals = [("syl_param_W1_0".into(), ParamValue::Nat(n))].into();
                let d = SimDesign::from_hwir(&design, "Top", &vals).unwrap();
                let mut sim = Simulator::new(&d);
                sim.eval_comb().unwrap();
                let bits = match chain {
                    "PREV+PREV" => n << depth,
                    "max(PREV,PREV)" => n,
                    _ => 1,
                };
                let width = (64 - (bits - 1).leading_zeros()).max(1);
                assert_eq!(
                    sim.read_named("z").unwrap(),
                    &Value::from_u64(64, (1u64 << width) - 1)
                );
            }
        }
    }
}

#[test]
fn branching_defaults_respect_the_existing_const_work_limit() {
    let mut params = "W0:nat,W1:nat".to_string();
    for i in 2..=30 {
        params.push_str(&format!(",W{i}:nat=W{}+W{}", i - 1, i - 2));
    }
    let text = format!(
        "cell Size<{params}>()->q:UInt<W30>{{q:=0}}
         cell Top<X:nat,Y:nat>(){{let v=place Size<X,Y>()}}"
    );
    reject(&text, "const evaluation exceeded sandbox limit");
}

#[test]
fn deeply_nested_static_expressions_stop_before_materializing_mux_trees() {
    for mut expr in ["X".to_string(), "Y".to_string()] {
        let sub = expr == "X";
        for _ in 0..26 {
            expr = if sub {
                format!("(64-{expr})")
            } else {
                format!("max(1,{expr})")
            };
        }
        for source in [
            format!("cell Top<X:nat,Y:nat,W:nat={expr}>(){{}}"),
            format!("cell Top<X:nat,Y:nat>(){{const W:nat={expr}}}"),
            format!("cell Top<X:nat,Y:nat>(){{const W:nat=match true{{true=>{expr},false=>1}}}}"),
            format!(
                "const X:nat=1 const Y:nat=2 const W:nat=select unique{{true=>{expr},true=>0,default=>1}} cell Top()->q:UInt<8>{{q:=W}}"
            ),
        ] {
            reject(&source, "const evaluation exceeded sandbox limit");
        }
        // A known match and an unconditional expression both fold to one
        // literal. No expanded mux tree reaches hardware in either case.
        let emit = |source: &str| {
            let design = MiddleCompiler::new().compile_sources(&[source]).unwrap();
            SystemVerilogBackend::new().emit(&design).unwrap()
        };
        let expected = if sub { 1 } else { 2 };
        let literal = emit(&format!("cell Top()->q:UInt<8>{{q:={expected}}}"));
        for value in [format!("match true{{true=>{expr},false=>1}}"), expr] {
            let source = format!(
                "const X:nat=1 const Y:nat=2 const W:nat={value} cell Top()->q:UInt<8>{{q:=W}}"
            );
            assert_eq!(emit(&source), literal);
        }
    }
}

#[test]
fn direct_dimension_arguments_share_the_static_expansion_limit() {
    let mut expr = "N".to_string();
    for i in 1..=24 {
        expr = format!("max({i},{expr})");
    }
    for source in [
        format!("cell Top<N:nat>(x:in UInt<{expr}>){{}}"),
        format!("cell Top<N:nat>(x:in [{expr}]Bit){{}}"),
        format!("cell Top<N:nat,W:nat=bits_of<UInt<{expr}>>()>(){{}}"),
        format!("cell C<W:nat>(){{}} cell Top<N:nat>(){{place C<{expr}>()}}"),
    ] {
        reject(&source, "const evaluation exceeded sandbox limit");
    }
}
