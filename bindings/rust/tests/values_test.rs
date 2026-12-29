use serde_json::json;
use syltest::{
    Bits, Error, IntoBits, Result,
    formal::{Property, bits, port, uint},
};

#[test]
fn unknown_and_high_impedance_are_distinct() -> Result<()> {
    let word = Bits::new("00Xz")?;
    assert_eq!(word.bits(), "00xz");
    assert!(!word.is_known());
    assert!(matches!(word.as_u64(), Err(Error::Unknown(_))));
    assert!(matches!(Bits::new("Z")?.as_bool(), Err(Error::Unknown(_))));
    assert!(Bits::new("00")?.as_bool().is_err());
    assert!(true.into_bits()?.as_bool()?);
    assert_eq!(serde_json::to_value(&word).unwrap(), "00xz");
    assert_eq!(serde_json::from_str::<Bits>("\"00xz\"").unwrap(), word);
    Ok(())
}

#[test]
fn wide_values_do_not_truncate() -> Result<()> {
    let max = u128::MAX.into_bits()?;
    assert_eq!(max.width(), 128);
    assert_eq!(max.as_u128()?, u128::MAX);
    assert!(matches!(max.as_u64(), Err(Error::Overflow(64))));
    let wide = Bits::new(format!("1{}", "0".repeat(256)))?;
    assert_eq!(wide.width(), 257);
    assert!(matches!(wide.as_u128(), Err(Error::Overflow(128))));
    assert_eq!(Bits::new(format!("{}11", "0".repeat(256)))?.as_u64()?, 3);
    Ok(())
}

#[test]
fn values_are_deliberately_unsigned_and_binary() -> Result<()> {
    for bad in ["", "0b1", "null", "01_11", " 101", "2", "0x10g"] {
        assert!(Bits::new(bad).is_err());
    }
    assert!(i128::MIN.into_bits().is_err());
    assert_eq!(0.into_bits()?.bits(), "0");
    assert_eq!(255.into_bits()?.bits(), "11111111");
    Ok(())
}

#[test]
fn formal_builder_emits_typed_property_nodes() {
    let prop = Property::assert(
        "ready",
        port("a").or(!port("b")).implies(port("q").eq(bits("00"))),
    )
    .when(port("en").past());
    assert_eq!(
        serde_json::to_value(prop).unwrap(),
        json!({
            "kind":"assert", "name":"ready", "enable":{"past":{"port":"en"}},
            "expr":{"implies":[
                {"or":[{"port":"a"},{"not":{"port":"b"}}]},
                {"eq":[{"port":"q"},{"bits":"00"}]}
            ]}
        })
    );
}

#[test]
fn excessive_expression_trees_are_rejected_before_launching_a_tool() {
    let design = syltest::Design::new("unavailable.syl", "Top").sylc("missing-sylc");
    let deep = (0..1000).fold(port("a"), |expr, _| !expr);
    let mut wide = port("a");
    for _ in 0..10 {
        wide = wide.clone().and(wide);
    }
    for expr in [deep, wide] {
        let job = design
            .formal()
            .property(Property::assert("check", bits("1")).when(expr));
        assert!(matches!(job.prove(), Err(Error::Invalid(_))));
    }
}

#[test]
fn repeating_an_enable_cannot_drop_an_earlier_constraint() {
    let design = syltest::Design::new("unavailable.syl", "Top").sylc("missing-sylc");
    for property in [
        Property::assert("check", port("q")),
        Property::assume("hold", port("en")),
        Property::cover("reach", port("q")),
    ] {
        let bad = property.when(bits("0")).when(bits("1"));
        let error = serde_json::to_value(&bad).unwrap_err();
        assert!(error.to_string().contains(".and()"));
        let result = design.formal().property(bad).prove();
        assert!(matches!(result, Err(Error::Invalid(reason)) if reason.contains(".and()")));
    }
}

#[test]
fn formal_unsigned_constants_check_width_before_padding() -> Result<()> {
    let literal = |n, w| serde_json::to_value(uint(n, w).unwrap()).unwrap();
    assert_eq!(literal(17u128, 8), json!({"bits":"00010001"}));
    assert_eq!(literal(0, 1), json!({"bits":"0"}));
    assert_eq!(
        literal(1 << 64, 65),
        json!({"bits":format!("1{}", "0".repeat(64))})
    );
    assert_eq!(literal(u128::MAX, 128), json!({"bits":"1".repeat(128)}));
    assert_eq!(literal(1, 4096)["bits"].as_str().unwrap().len(), 4096);
    assert!(matches!(uint(256u16, 8), Err(Error::Overflow(8))));
    assert!(matches!(uint(u128::MAX, 127), Err(Error::Overflow(127))));
    assert!(uint(-1, 8).is_err());
    assert!(uint(0, 0).is_err());
    assert!(uint(0, 4097).is_err());
    Ok(())
}

#[test]
fn duplicate_names_nested_past_and_nonbinary_bits_fail_before_launch() {
    let design = syltest::Design::new("unavailable.syl", "Top").sylc("missing-sylc");
    let nested = port("a").past().eq(port("b")).past();
    for job in [
        design
            .formal()
            .assume("same", bits("1"))
            .assert("same", port("a")),
        design.formal().assert("bad", nested.clone()),
        design
            .formal()
            .property(Property::assert("bad", bits("0")).when(nested)),
        design.formal().assert("bad", bits("")),
        design.formal().assert("bad", bits("10xz")),
        design.formal().assert("bad", bits("1".repeat(4097))),
    ] {
        assert!(matches!(job.prove(), Err(Error::Invalid(_))));
    }
}
