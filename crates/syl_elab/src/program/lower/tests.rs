use super::{ElabProgram, ProgramLoweringInput};
use crate::{
    program::design::{ElabDefKind, ElabResolution},
    tir::{BindingRef, TirType},
};
use std::collections::BTreeMap;
use syl_hir::{
    DefId, ExprId, HirDef, HirDefKind, HirDesign, HirEnumVariant, HirEnumVariantKey, HirExpr,
    HirLocal, HirLocalKind, HirPath, HirResolution, LocalId,
};
use syl_span::Span;

struct TestProgramInput {
    hir: HirDesign,
    visible_defs: BTreeMap<DefId, Vec<DefId>>,
    expr_resolutions: BTreeMap<ExprId, HirResolution>,
    binding_types: BTreeMap<BindingRef, TirType>,
    expr_types: BTreeMap<ExprId, TirType>,
    enum_variant_values: BTreeMap<HirEnumVariantKey, u64>,
}

impl ProgramLoweringInput for TestProgramInput {
    fn hir(&self) -> &HirDesign {
        &self.hir
    }

    fn visible_def_ids(&self, owner: DefId) -> Vec<DefId> {
        self.visible_defs.get(&owner).cloned().unwrap_or_default()
    }

    fn expr_resolution(&self, expr: ExprId) -> Option<HirResolution> {
        self.expr_resolutions.get(&expr).copied()
    }

    fn binding_type(&self, binding: BindingRef) -> Option<TirType> {
        self.binding_types.get(&binding).cloned()
    }

    fn expr_type(&self, expr: ExprId) -> Option<TirType> {
        self.expr_types.get(&expr).cloned()
    }

    fn enum_variant_value(&self, key: &HirEnumVariantKey) -> Option<u64> {
        self.enum_variant_values.get(key).copied()
    }
}

#[test]
fn lowers_program_from_small_table_backed_fixture() {
    let span = Span::default();
    let owner = DefId::new(0);
    let enum_def = DefId::new(1);
    let method_def = DefId::new(2);
    let local = LocalId::new(0);
    let expr = ExprId::new(0);
    let red = HirEnumVariantKey::new(enum_def, "Red");
    let blue = HirEnumVariantKey::new(enum_def, "Blue");

    let mut hir = HirDesign::empty();
    *hir.defs_mut() = vec![
        HirDef::new(
            owner,
            "Owner".to_string(),
            HirPath::new(vec!["pkg".to_string(), "Owner".to_string()]),
            HirDefKind::Const,
            span,
        ),
        HirDef::new(
            enum_def,
            "Color".to_string(),
            HirPath::new(vec!["pkg".to_string(), "Color".to_string()]),
            HirDefKind::Enum,
            span,
        ),
        HirDef::new(
            method_def,
            "decode".to_string(),
            HirPath::new(vec!["pkg".to_string(), "decode".to_string()]),
            HirDefKind::Fn,
            span,
        ),
    ];
    *hir.locals_mut() = vec![HirLocal::new(
        local,
        owner,
        "flag".to_string(),
        HirLocalKind::Let,
        span,
    )];
    *hir.exprs_mut() = vec![HirExpr::new(expr, owner, span)];
    hir.register_extension_method(enum_def, "decode".to_string(), method_def);
    hir.enum_variants_mut()
        .insert(red.clone(), HirEnumVariant::new(enum_def, "Red", 1, span));
    hir.enum_variants_mut()
        .insert(blue.clone(), HirEnumVariant::new(enum_def, "Blue", 4, span));

    let input = TestProgramInput {
        hir,
        visible_defs: BTreeMap::from([(owner, vec![enum_def])]),
        expr_resolutions: BTreeMap::from([(expr, HirResolution::Def(enum_def))]),
        binding_types: BTreeMap::from([(BindingRef::Local(local), TirType::Bool)]),
        expr_types: BTreeMap::from([(expr, TirType::Nat)]),
        enum_variant_values: BTreeMap::from([(red, 1), (blue, 4)]),
    };

    let program = ElabProgram::from_input(&input);

    assert_eq!(program.def_kind(enum_def), Some(ElabDefKind::Enum));
    assert_eq!(program.resolve_def_id(owner, "Color"), Some(enum_def));
    assert_eq!(
        program.canonical_path(enum_def).map(|path| path.display()),
        Some("pkg.Color".to_string())
    );
    assert_eq!(
        program.expr_resolutions_by_id.get(&(owner, expr)),
        Some(&ElabResolution::Def(enum_def))
    );
    assert_eq!(program.expr_types.get(&(owner, expr)), Some(&TirType::Nat));
    assert_eq!(program.local_types.get(&local), Some(&TirType::Bool));
    assert_eq!(
        program.enum_variant_value_for_def(enum_def, "Blue"),
        Some(4)
    );
    assert_eq!(
        program.extension_methods_for(enum_def, "decode"),
        &[method_def]
    );
}

#[test]
fn constant_aliases_share_visible_names_only_in_their_own_package() {
    let mut hir = HirDesign::empty();
    for (index, (package, name)) in [
        ("a", "A"),
        ("a", "B"),
        ("b", "A"),
        ("b", "B"),
        ("left", "Width"),
        ("right", "Width"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = DefId::new(index);
        let path = HirPath::new(vec![package.to_owned(), name.to_owned()]);
        hir.defs_mut().push(HirDef::new(
            id,
            name.to_owned(),
            path.clone(),
            HirDefKind::Const,
            Span::default(),
        ));
        hir.canonical_def_names_mut().insert(path, id);
    }
    for (package, imported) in [("a", "left"), ("b", "right")] {
        hir.imports_mut().push(syl_hir::HirImport::new(
            vec![imported.to_owned(), "Width".to_owned()],
            HirPath::new(vec![package.to_owned()]),
            Span::default(),
        ));
    }
    let input = TestProgramInput {
        visible_defs: hir
            .defs()
            .iter()
            .map(|def| (def.id, hir.visible_def_ids(def.id)))
            .collect(),
        hir,
        expr_resolutions: BTreeMap::new(),
        binding_types: BTreeMap::new(),
        expr_types: BTreeMap::new(),
        enum_variant_values: BTreeMap::new(),
    };
    let program = ElabProgram::from_input(&input);
    assert_eq!(program.visible_defs.len(), 4);
    for i in 0..4 {
        assert_eq!(
            program.resolve_def_id(DefId::new(i), "Width"),
            Some(DefId::new(4 + i / 2))
        );
    }
}
