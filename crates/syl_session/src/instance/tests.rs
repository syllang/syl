use super::*;
use crate::{AnalysisHost, DocumentUri, DocumentVersion};
use serde_json::json;

const SOURCE: &str = "cell Link<N:nat, W:nat=N+1, FLIP:bool=true>(
    x:in UInt<W>, y:out UInt<W>
) { if FLIP { y := not x } else { y := x } }";

fn snapshot(text: &str) -> AnalysisSnapshot {
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new("untitled:syl/design"),
        text.into(),
        DocumentVersion::new(1),
    );
    let snapshot = host.snapshot().unwrap();
    assert!(
        snapshot.diagnostics().is_empty(),
        "{:?}",
        snapshot.diagnostics()
    );
    assert!(
        snapshot.semantic_diagnostics().is_empty(),
        "{:?}",
        snapshot.semantic_diagnostics()
    );
    snapshot
}

fn concrete(snapshot: &AnalysisSnapshot) -> Instance {
    let bindings = parse_parameters(&["N=7".into(), "FLIP=false".into()]).unwrap();
    Instance::resolve(snapshot, None, "Link", &bindings, InstanceMode::Concrete).unwrap()
}

#[test]
fn incomplete_elaboration_keeps_the_original_design_error() {
    let mut host = AnalysisHost::new();
    host.open_document(
        DocumentUri::new("untitled:syl/design"),
        "cell Broken(q: inout [4] Bit, d: in Bit) { q[7] := d }".into(),
        DocumentVersion::new(1),
    );
    let snapshot = host.snapshot().unwrap();
    assert!(snapshot.hwir().is_none());
    let error = &snapshot.semantic_diagnostics()[0];
    for mode in [InstanceMode::Concrete, InstanceMode::Template] {
        let result = Instance::resolve(&snapshot, None, "Broken", &Bindings::new(), mode);
        let Err(InstanceError::Diagnostic(diagnostic)) = result else {
            panic!("missing source diagnostic: {result:?}");
        };
        assert_eq!(&*diagnostic, error);
    }
}

#[test]
fn concrete_records_typed_overrides_defaults_and_physical_port_widths() {
    let snapshot = snapshot(SOURCE);
    let instance = concrete(&snapshot);
    assert_eq!(instance.top(), "design.Link");
    let (values, widths) = specialize(&snapshot, instance.top(), &instance.overrides()).unwrap();
    assert_eq!(&values, instance.parameters());
    assert_eq!(&widths, instance.port_widths());
    assert_eq!(instance.module(), "Link");
    assert_eq!(instance.parameters()["W"], ParamValue::Nat(8));
    assert_eq!(instance.parameters()["FLIP"], ParamValue::Bool(false));
    assert_eq!(instance.defaulted(), ["W"]);
    assert_eq!(instance.overrides().len(), 2);
    assert_eq!(
        instance.port_widths(),
        &BTreeMap::from([("x".into(), 8), ("y".into(), 8)])
    );
    assert_eq!(instance.inputs()[0].sha256, sha256(SOURCE));
    let record = serde_json::to_value(&instance).unwrap();
    assert_eq!(
        record["parameters"],
        json!({"N":"7", "W":"8", "FLIP":false})
    );
    let decoded = serde_json::from_value::<Instance>(record).unwrap();
    decoded.verify(&snapshot, None).unwrap();
    assert_eq!(decoded, instance);
    assert_eq!(decoded.digest(), instance.digest());
}

#[test]
fn template_has_no_synthetic_values_or_port_widths() {
    let snapshot = snapshot(SOURCE);
    let instance = Instance::resolve(
        &snapshot,
        None,
        "Link",
        &Bindings::new(),
        InstanceMode::Template,
    )
    .unwrap();
    assert!(instance.parameters().is_empty());
    assert!(instance.defaulted().is_empty());
    assert!(instance.port_widths().is_empty());
    instance.verify(&snapshot, None).unwrap();
    let values = parse_parameters(&["N=7".into()]).unwrap();
    assert!(Instance::resolve(&snapshot, None, "Link", &values, InstanceMode::Template).is_err());
}

#[test]
fn rejects_duplicate_wrong_kind_unknown_missing_and_invalid_parameters() {
    let snapshot = snapshot(SOURCE);
    for args in [
        vec!["N=7", "N=8"],
        vec!["N=-1"],
        vec!["N"],
        vec!["FLIP=True"],
    ] {
        assert!(parse_parameters(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
    }
    for (args, expected) in [
        (vec![], "missing parameter"),
        (vec!["N=true"], "wrong parameter type"),
        (vec!["N=1", "FLIP=0"], "wrong parameter type"),
        (vec!["N=1", "UNKNOWN=2"], "unknown parameter"),
        (vec!["N=1", "W=0"], "invalid width"),
    ] {
        let values =
            parse_parameters(&args.into_iter().map(String::from).collect::<Vec<_>>()).unwrap();
        let err = Instance::resolve(&snapshot, None, "Link", &values, InstanceMode::Concrete)
            .unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
    }
}

#[test]
fn strict_json_keeps_named_fields_unique_maps_and_exact_naturals() {
    let snapshot = snapshot(SOURCE);
    let json = serde_json::to_string(&concrete(&snapshot)).unwrap();
    for (from, to) in [
        (r#""schema_version":1"#, r#""schema_version":2"#),
        (r#""schema_version":1"#, r#""extra":1,"schema_version":1"#),
        (r#""N":"7""#, r#""N":"7","N":"7""#),
        (r#""x":8"#, r#""x":8,"x":8"#),
        (r#""N":"7""#, r#""N":7"#),
        (r#""N":"7""#, r#""N":"07""#),
        (r#""N":"7""#, r#""N":"18446744073709551616""#),
        (r#""FLIP":false"#, r#""FLIP":"false""#),
    ] {
        assert!(json.contains(from), "{from}: {json}");
        assert!(
            serde_json::from_str::<Instance>(&json.replace(from, to)).is_err(),
            "{to}"
        );
    }
    let mut value = serde_json::from_str::<serde_json::Value>(&json).unwrap();
    for malformed in [json!(null), json!("ff"), json!(42)] {
        let mut invalid = value.clone();
        invalid["resources"] = json!([{
            "source":"declaration", "path":"fw.hex", "declared":"fw.hex", "sha256":malformed
        }]);
        assert!(serde_json::from_value::<Instance>(invalid).is_err());
    }
    for malformed in [
        "f".repeat(63),
        "a".repeat(65),
        "F".repeat(64),
        "x".repeat(64),
    ] {
        value["inputs"][0]["sha256"] = json!(malformed);
        assert!(serde_json::from_value::<Instance>(value.clone()).is_err());
    }
    value["inputs"][0] =
        json!({"kind":"manifest","path":"syl.toml","module":null,"sha256":sha256(SOURCE)});
    assert!(serde_json::from_value::<Instance>(value.clone()).is_err());
    value["inputs"][0] = json!(["source", "design.syl", "design", sha256(SOURCE)]);
    assert!(serde_json::from_value::<Instance>(value).is_err());
}

#[test]
fn stale_source_and_derived_values_are_rejected() {
    let initial = snapshot(SOURCE);
    let instance = concrete(&initial);
    let edited = snapshot(&format!("// edited\n{SOURCE}"));
    assert_ne!(source_digest(&initial), source_digest(&edited));
    assert!(matches!(
        instance.verify(&edited, None),
        Err(InstanceError::Mismatch(_))
    ));
    for (path, replacement) in [
        ("/parameters/W", json!("12")),
        ("/parameters/N", json!("8")),
        ("/port_widths/x", json!(9)),
        ("/module", json!("Other")),
        ("/tool_version", json!("unexpected")),
        ("/defaulted", json!(["FLIP", "W"])),
    ] {
        let mut record = serde_json::to_value(&instance).unwrap();
        *record.pointer_mut(path).unwrap() = replacement;
        let mutated = serde_json::from_value::<Instance>(record).unwrap();
        assert!(mutated.verify(&initial, None).is_err(), "{path}");
    }
}

#[test]
fn comparison_ignores_only_project_source_bytes() {
    let saved = concrete(&snapshot(SOURCE));
    let edited = snapshot(&format!("// fixed\n{SOURCE}"));
    let current = saved.compare_sources(&edited, None).unwrap();
    assert_eq!(current, concrete(&edited));
    assert_ne!(current.digest(), saved.digest());
    assert!(saved.verified(&edited, None).is_err());

    let width = snapshot(&SOURCE.replace("W:nat=N+1", "W:nat=N+2"));
    assert!(saved.compare_sources(&width, None).is_err());
    for kind in [
        InputKind::StandardLibrary,
        InputKind::Dependency,
        InputKind::Manifest,
        InputKind::OpaqueSummary,
        InputKind::DependencyLock,
    ] {
        let mut changed = saved.clone();
        changed.0.inputs[0].kind = kind;
        assert!(changed.compare_sources(&edited, None).is_err());
    }
    let mut changed = saved.clone();
    changed.0.inputs[0].path = "other.syl".into();
    assert!(changed.compare_sources(&edited, None).is_err());
}

#[test]
fn trusted_summary_pins_must_match_the_snapshot_overlay() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("link.syl");
    let summary = root.join("summary.json");
    let metadata =
        r#"{"schema_version":1,"summaries":[{"kind":"extern_cell","callable":"Vendor"}]}"#;
    fs::write(&file, SOURCE).unwrap();
    fs::write(&summary, metadata).unwrap();
    let config = root.join("syl.toml");
    fs::write(&config, "[paths]\nopaque_summaries=['summary.json']\n").unwrap();
    let manifest = ProjectManifest::load(&config).unwrap();
    let mut host = AnalysisHost::from_manifest(&manifest).unwrap();
    let first = host.load(std::slice::from_ref(&file)).unwrap();
    let select = |snapshot: &AnalysisSnapshot, project: Option<&ProjectManifest>| {
        Instance::resolve(
            snapshot,
            project,
            "Link",
            &Bindings::new(),
            InstanceMode::Template,
        )
    };
    let instance = select(&first, Some(&manifest)).unwrap();
    let pin = instance
        .inputs()
        .iter()
        .find(|pin| pin.kind == InputKind::OpaqueSummary)
        .unwrap();
    assert_eq!(pin.path, "summary.json");
    assert_eq!(pin.sha256, sha256(metadata));
    assert!(select(&first, None).is_err());

    fs::write(&summary, metadata.replace("Vendor", "Another")).unwrap();
    assert!(matches!(
        select(&first, Some(&manifest)),
        Err(InstanceError::Mismatch(_))
    ));
    // Validation of an existing source map only needs the frozen hardware.
    let bindings = parse_parameters(&["N=7".into()]).unwrap();
    let (effective, widths) = specialize(&first, instance.top(), &bindings).unwrap();
    assert_eq!(effective["W"], ParamValue::Nat(8));
    assert_eq!(widths["x"], 8);
    let second = AnalysisHost::from_manifest(&manifest)
        .unwrap()
        .load(&[file])
        .unwrap();
    let current = select(&second, Some(&manifest)).unwrap();
    assert_ne!(instance.digest(), current.digest());
    assert!(matches!(
        instance.verify(&second, Some(&manifest)),
        Err(InstanceError::Mismatch(_))
    ));
    assert!(instance.compare_sources(&second, Some(&manifest)).is_err());
}

#[test]
fn snapshot_specialization_rechecks_concrete_projections() {
    let project = snapshot("cell Buf<K:nat=3>(q:inout [pow2(K)] Bit,d:in Bit) { q[7]:=d }");
    let bad = Bindings::from([("K".into(), ParamValue::Nat(2))]);
    let err = specialize(&project, "Buf", &bad).unwrap_err();
    let InstanceError::Diagnostic(diagnostic) = err else {
        panic!("{err}")
    };
    assert_eq!(
        diagnostic.code.as_deref(),
        Some("E_MIDDLE_DRIVER_PLACE_OUT_OF_BOUNDS")
    );
    let (bindings, widths) = specialize(&project, "Buf", &Bindings::new()).unwrap();
    assert_eq!(bindings["K"], ParamValue::Nat(3));
    assert_eq!(widths["q"], 8);
}

#[test]
fn standalone_handoff_permits_only_the_module_prefix_to_change() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("examples/verify/link.syl");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, SOURCE).unwrap();
    let mut original =
        AnalysisHost::with_config(crate::ProjectConfig::new().with_workspace_root(root.clone()));
    let first = original.load(std::slice::from_ref(&file)).unwrap();
    let saved = concrete(&first);
    assert_eq!(saved.top(), "examples.verify.link.Link");

    let copy = root.join("link.syl");
    fs::copy(&file, &copy).unwrap();
    let mut new =
        AnalysisHost::with_config(crate::ProjectConfig::new().with_workspace_root(root.clone()));
    let second = new.load(std::slice::from_ref(&copy)).unwrap();
    let moved = saved.verified(&second, None).unwrap();
    assert_eq!(moved.top(), "link.Link");
    assert_eq!(moved, concrete(&second));
    assert_eq!(saved.top(), "examples.verify.link.Link");

    fs::write(&copy, format!("{SOURCE}\n")).unwrap();
    let edited = new.load(&[copy]).unwrap();
    assert!(matches!(
        saved.verified(&edited, None),
        Err(InstanceError::Mismatch(_))
    ));
    let renamed = root.join("other.syl");
    fs::copy(&file, &renamed).unwrap();
    let third = new.load(&[renamed]).unwrap();
    assert!(saved.verified(&third, None).is_err());
}
