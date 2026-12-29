use super::*;
use crate::AnalysisHost;
use std::{fs, path::Path};
use tempfile::tempdir;

const SOURCE: &str = r#"cell Rom(clk: in Clock) -> q: UInt<8> {
    @mem_init_file("fw.hex")
    mem words: [4] UInt<8>
    q := mem_read_comb(words, 2)
}
cell Other(clk: in Clock) -> q: UInt<8> {
    @mem_init_file("unused.hex") mem data: [1] UInt<8>
    q := mem_read_comb(data, 0)
}"#;
const IMAGE: &[u8] = b"@2 5a\r\n";

fn project(root: &Path, pin: Option<&str>) -> (AnalysisSnapshot, ProjectManifest) {
    let pin = pin.map(|s| format!("sha256 = '{s}'")).unwrap_or_default();
    let path = root.join("syl.toml");
    fs::write(
        &path,
        format!(
            r#"schema_version = 1
[resources."fw.hex"]
path = "rom data.hex"
{pin}
[resources."unused.hex"]
path = "not built yet.hex"
"#
        ),
    )
    .unwrap();
    let manifest = ProjectManifest::load(&path).unwrap();
    let src = root.join("memory.syl");
    fs::write(&src, SOURCE).unwrap();
    let snapshot = AnalysisHost::with_config(manifest.to_project_config())
        .load(&[src])
        .unwrap();
    assert!(
        snapshot.semantic_diagnostics().is_empty(),
        "{:?}",
        snapshot.semantic_diagnostics()
    );
    (snapshot, manifest)
}

fn instance(snapshot: &AnalysisSnapshot, inputs: &ResourceInputs) -> Result<Instance> {
    Instance::resolve_with_resources(
        snapshot,
        "Rom",
        &Bindings::new(),
        InstanceMode::Concrete,
        inputs,
    )
}

fn diagnostic(error: InstanceError) -> String {
    let InstanceError::Diagnostic(d) = error else {
        panic!("{error}")
    };
    assert_eq!(
        &SOURCE[d.span.start..d.span.end],
        r#"@mem_init_file("fw.hex")"#
    );
    d.message
}

#[test]
fn configured_images_are_verified_as_bytes_once_per_invocation() {
    let dir = tempdir().unwrap();
    let pin = sha256(IMAGE);
    let (snapshot, manifest) = project(dir.path(), Some(&pin.to_ascii_uppercase()));
    let path = dir.path().join("rom data.hex");
    let inputs = ResourceInputs::new(Some(&manifest));
    let error = diagnostic(instance(&snapshot, &inputs).unwrap_err());
    assert!(error.contains("rom data.hex"), "{error}");
    fs::write(&path, IMAGE).unwrap();
    let saved = instance(&snapshot, &inputs).unwrap();
    let [image] = saved.resources() else { panic!() };
    assert_eq!(image.declared(), "fw.hex");
    assert_eq!(image.source(), ResourceSource::Manifest);
    assert_eq!(image.path(), "rom data.hex");
    assert_eq!(image.sha256(), Some(pin.as_str()));
    fs::write(&path, [0xff]).unwrap();
    assert_eq!(inputs.read("fw.hex").unwrap().as_bytes(), IMAGE);
    let error = diagnostic(saved.verify(&snapshot, Some(&manifest)).unwrap_err());
    for expected in ["SHA-256", &pin, &sha256([0xff]), "rom data.hex"] {
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn unpinned_project_images_are_pinned_by_export_and_survive_relocation() {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    for root in [&a, &b] {
        fs::write(root.path().join("rom data.hex"), IMAGE).unwrap();
    }
    let (snapshot, manifest) = project(a.path(), None);
    let saved = instance(&snapshot, &ResourceInputs::new(Some(&manifest))).unwrap();
    let (other, relocated) = project(b.path(), None);
    saved.verify(&other, Some(&relocated)).unwrap();
    fs::write(b.path().join("rom data.hex"), b"@2 ff").unwrap();
    let error = diagnostic(saved.verify(&other, Some(&relocated)).unwrap_err());
    assert!(error.contains(&sha256(IMAGE)), "{error}");
    let error = diagnostic(saved.compare_sources(&other, Some(&relocated)).unwrap_err());
    assert!(error.contains(&sha256(IMAGE)), "{error}");
}

#[test]
fn overrides_require_an_explicit_binding_and_cannot_bypass_pins() {
    let dir = tempdir().unwrap();
    let (snapshot, manifest) = project(dir.path(), Some(&sha256(IMAGE)));
    let args = || [("fw.hex".to_owned(), "override.hex".into())];
    let inputs = ResourceInputs::with_overrides(Some(&manifest), dir.path(), args()).unwrap();
    let path = dir.path().join("override.hex");
    fs::write(&path, b"00").unwrap();
    let error = diagnostic(instance(&snapshot, &inputs).unwrap_err());
    assert!(
        error.contains("override.hex") && error.contains("SHA-256"),
        "{error}"
    );
    fs::write(&path, IMAGE).unwrap();
    let saved = instance(&snapshot, &inputs).unwrap();
    assert_eq!(saved.resources()[0].source(), ResourceSource::Override);
    assert_eq!(saved.resources()[0].path(), "override.hex");
    assert_eq!(inputs.override_paths().count(), 1);
    assert_eq!(manifest.resource_paths().count(), 2);
    let inputs = ResourceInputs::with_overrides(None, dir.path(), args()).unwrap();
    let standalone = Instance::resolve_with_resources(
        &snapshot,
        "Rom",
        &Bindings::new(),
        InstanceMode::Concrete,
        &inputs,
    )
    .unwrap();
    assert_eq!(standalone.resources()[0].path(), "override.hex");
    let error = diagnostic(standalone.verify(&snapshot, None).unwrap_err());
    assert!(
        error.contains("missing explicit resource override"),
        "{error}"
    );
    assert!(
        ResourceInputs::with_overrides(
            Some(&manifest),
            dir.path(),
            args().into_iter().chain(args())
        )
        .is_err()
    );
    let wrong =
        ResourceInputs::with_overrides(Some(&manifest), dir.path(), [("unused.hex".into(), path)])
            .unwrap();
    assert!(
        instance(&snapshot, &wrong)
            .unwrap_err()
            .to_string()
            .contains("not declared")
    );
}

#[test]
fn every_declaration_enforces_its_own_pin_on_a_shared_cached_file() {
    let dir = tempdir().unwrap();
    let (_, manifest) = project(dir.path(), Some(&sha256(IMAGE)));
    fs::write(dir.path().join("rom data.hex"), "55").unwrap();
    let inputs = ResourceInputs::with_overrides(
        Some(&manifest),
        dir.path(),
        [("alias".into(), "rom data.hex".into())],
    )
    .unwrap();
    assert_eq!(&*inputs.read("alias").unwrap(), "55");
    assert!(inputs.read("fw.hex").unwrap_err().contains("SHA-256"));
}

#[test]
fn reject_malformed_resource_configuration_before_loading_any_files() {
    let dir = tempdir().unwrap();
    let manifest = dir.path().join("syl.toml");
    for entry in [
        "[resources.fw]\npath='fw'",
        "schema_version=1\n[resources.fw]\npath='/absolute'",
        "schema_version=1\n[resources.fw]\npath='C:\\firmware'",
        "schema_version=1\n[resources.fw]\npath=' '",
        "schema_version=1\n[resources.'']\npath='firmware'",
        "schema_version=1\n[resources.fw]\npath='fw'\nsha256='abcd'",
        "schema_version=1\n[resources.fw]\npath='fw'\nsha25='bad'",
    ] {
        fs::write(&manifest, entry).unwrap();
        assert!(ProjectManifest::load(&manifest).is_err(), "{entry}");
    }
}
