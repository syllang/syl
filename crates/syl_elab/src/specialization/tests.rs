use super::{
    Bindings, Generate, ParamValue, SourceName, bindings, dimension, instance_parameters, number,
};
use syl_hw::{
    HwBinaryOp, HwExpansion, HwExpr, HwInstance, HwOrigin, HwParam, HwParamBind, ParametricHwModule,
};
use syl_span::SourceId;

#[test]
fn defaults_bind_in_order_and_only_source_defaults_count() {
    let module = ParametricHwModule::new(
        "Stage",
        vec![
            HwParam::new("N", "1"),
            HwParam::new("W", "1").with_default_expr(Some(HwExpr::Binary {
                op: HwBinaryOp::Mul,
                left: Box::new(HwExpr::Ident("N".into())),
                right: Box::new(HwExpr::Int(2)),
            })),
            HwParam::new("FAST", "false")
                .with_bool(true)
                .with_default_expr(Some(HwExpr::Bool(false))),
        ],
        vec![],
        vec![],
    );
    let env = Bindings::from([("M".into(), ParamValue::Nat(3))]);
    let child = HwInstance::new(
        "Stage",
        vec![HwParamBind::new("N", "add(M,1)")],
        "s",
        vec![],
    );
    let args = instance_parameters(&module, &child, &env, "Top.s").unwrap();
    let bound = bindings(&module, &args).unwrap();
    assert_eq!(bound["W"], ParamValue::Nat(8));
    assert_eq!(bound["FAST"], ParamValue::Bool(false));
    assert_eq!(dimension("(W-2)*3", &bound), Ok(18));
    for bad in [
        Bindings::new(),
        Bindings::from([("N".into(), ParamValue::Bool(true))]),
        Bindings::from([
            ("N".into(), ParamValue::Nat(1)),
            ("UNKNOWN".into(), ParamValue::Nat(1)),
        ]),
    ] {
        assert!(bindings(&module, &bad).is_err());
    }
    assert!(number("sub(M,4)", &env).is_err());
    assert!(dimension("0", &env).is_err());
}

#[test]
fn generated_names_retain_inline_frames_without_repeating_a_bound_index() {
    let id = SourceId::new(3);
    let origin = HwOrigin::new(
        id,
        2,
        5,
        vec![
            HwExpansion::new("Row", "outer", id, 20, 30),
            HwExpansion::new("Buffer", "outer_cell", id, 40, 50)
                .with_source_name(Some("stage[i]".into())),
        ],
    )
    .with_source_field(Some("stream.data".into()));
    let generates = [
        Generate {
            label: "block".into(),
            iteration: None,
        },
        Generate {
            label: "lanes[2]".into(),
            iteration: Some(("i".into(), 2)),
        },
    ];
    let name = SourceName::from_physical("Top", &generates, "outer_cell_stream_data", &origin);
    assert_eq!(name.path, "Top.block.outer.stage[2].stream.data");
    assert_eq!(name.name, "stream.data");
    assert_eq!(
        name.expansions,
        ["Top.block.outer", "Top.block.outer.stage[2]"]
    );
}

#[test]
fn hw_dimensions_keep_shift_clog2_and_ternary_spellings() {
    let env = Bindings::from([("N".into(), ParamValue::Nat(9))]);
    for (text, expected) in [
        ("$clog2(N)", 4),
        ("call($clog2,N)", 4),
        ("$clog2((65'(N) << 65'd34))", 38),
        ("(65'(N) + 65'd4294967296)", 4294967305),
        ("65'd18446744073709551615", u64::MAX),
        ("32'((65'd4294967296 / 65'd2))", 2147483648),
        ("(N > 1 ? $clog2(N) : 1)", 4),
        ("(N < 1 ? N : 5)", 5),
        ("N >>> 2", 2),
        ("N >> 1", 4),
        ("shr(N,99)", 0),
        ("ashr(N,2)", 2),
    ] {
        assert_eq!(number(text, &env), Ok(expected), "{text}");
    }
    for malformed in [
        "65'd",
        "65'd18446744073709551616",
        "32'(65'd4294967296)",
        "65'(N - 10)",
        "65'd1 << 65'd64",
    ] {
        assert!(number(malformed, &env).is_err(), "{malformed}");
    }
}

#[test]
fn only_colliding_child_locals_gain_a_scope_in_any_declaration_order() {
    for reversed in [true, false] {
        let mut paths = [
            ("Top.节点[3].valid".to_owned(), "valid"),
            ("Top.节点[3].valid".to_owned(), "节点[3].valid"),
            ("Top.节点[3].data".to_owned(), "data"),
        ];
        if reversed {
            paths.reverse();
        }
        super::qualify_local_paths(paths.iter_mut().map(|(p, name)| (p, *name, None))).unwrap();
        if reversed {
            paths.reverse();
        }
        assert_eq!(paths[0].0, "Top.节点[3].$local.valid");
        assert_eq!(paths[1].0, "Top.节点[3].valid");
        assert_eq!(paths[2].0, "Top.节点[3].data");
    }
}

#[test]
fn malformed_duplicate_siblings_or_reserved_scopes_still_fail() {
    for extra in ["Top.item.valid", "Top.item.$local.valid"] {
        let mut paths = [
            ("Top.item.valid".to_owned(), "item.valid"),
            ("Top.item.valid".to_owned(), "valid"),
            (extra.to_owned(), "valid"),
        ];
        assert!(super::qualify_local_paths(paths.iter_mut().map(|(p, n)| (p, *n, None))).is_err());
    }
}

#[test]
fn lexical_shadows_in_folded_blocks_use_declaration_order() {
    let mut paths = [
        ("Top.p".to_owned(), 87),
        ("Top.p".to_owned(), 14),
        ("Top.p".to_owned(), 34),
    ];
    super::qualify_local_paths(paths.iter_mut().map(|(p, i)| (p, "p", Some(*i)))).unwrap();
    assert_eq!(paths[1].0, "Top.p");
    assert_eq!(paths[2].0, "Top.$local.p");
    assert_eq!(paths[0].0, "Top.$local[1].p");
}

#[test]
fn very_deep_static_inputs_fail_cleanly_without_limiting_long_flat_sums() {
    let env = Bindings::new();
    let width = format!("{}1{}", "(".repeat(80), ")".repeat(80));
    assert_eq!(dimension(&width, &env), Ok(1));
    let sum = "1+".repeat(4096) + "1";
    assert_eq!(dimension(&sum, &env), Ok(4097));
    for prefix in [
        "(",
        "!",
        "-",
        "add(",
        "mux(",
        "$clog2(",
        "1 || 1 && 1 + 1 * (",
    ] {
        let nested = prefix.repeat(20_000) + "1";
        let err = number(&nested, &env).unwrap_err();
        assert!(err.contains("nesting"), "{err}");
    }
}
