use super::{DriverExpr, DriverObjectTable, DriverPlaceResolver};
use crate::eir::{EirBinaryOp, EirExpr, EirGuard, EirPlace};

#[test]
fn driver_expr_rejects_unsupported_eir_expr() {
    let expr = EirExpr::mux(
        EirExpr::ident("cond"),
        EirExpr::unsupported("bad branch"),
        EirExpr::Int(0),
    );

    assert!(DriverExpr::from_eir_expr(&expr).is_err());
}

#[test]
fn place_resolver_rejects_unsupported_projection_index() {
    let mut objects = DriverObjectTable::new();
    objects.intern_with_bound("Top", "word", &"8".into(), &EirGuard::root());
    let scope = EirGuard::root();
    let resolver = DriverPlaceResolver::new("Top", &scope, &objects);
    let place = EirPlace::Index {
        base: Box::new(EirPlace::Ident("word".to_string())),
        index: EirExpr::unsupported("bad index"),
    };

    assert!(resolver.resolve_place(&place).is_err());
}

#[test]
fn place_resolver_rejects_unknown_ident() {
    let objects = DriverObjectTable::new();
    let scope = EirGuard::root();
    let resolver = DriverPlaceResolver::new("Top", &scope, &objects);
    let place = EirPlace::Ident("missing".to_string());

    let error = resolver
        .resolve_place(&place)
        .expect_err("unknown EIR place root must not become a string fallback");

    assert_eq!(
        error,
        super::DriverPlaceError::UnknownObject {
            module: "Top".to_string(),
            name: "missing".to_string()
        }
    );
}

#[test]
fn additive_indices_require_one_variable_and_checked_offsets() {
    let add = |a, b| EirExpr::binary(EirBinaryOp::Add, a, b);
    let plus = |a, b| DriverExpr::from_eir_expr(&add(a, b)).unwrap();
    let i = EirExpr::ident("i");
    let offset = plus(EirExpr::Int(2), add(i.clone(), EirExpr::Int(1)));
    assert_eq!(offset.index_with_offset(), Some(("i", 3)));
    assert_eq!(offset.constant_index(), None);
    assert_eq!(
        plus(EirExpr::Int(2), EirExpr::Int(1)).constant_index(),
        Some(3)
    );
    assert_eq!(plus(i.clone(), i.clone()).index_with_offset(), None);
    assert_eq!(
        plus(add(i, EirExpr::Int(u64::MAX)), EirExpr::Int(1)).index_with_offset(),
        None
    );
    assert_eq!(
        plus(EirExpr::Int(u64::MAX), EirExpr::Int(1)).constant_index(),
        None
    );
}
