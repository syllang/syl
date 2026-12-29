use crate::{
    AnalysisHost, AnalysisSnapshot, CancellationToken, DocumentUri, DocumentVersion,
    ImportResolver, ProjectError, ProjectManifest, manifest::tests::TempDir,
};
use std::{fs, path::PathBuf};
use syl_syntax::Item;

const ROOT: &str = r#"schema_version = 1
[project]
name = "app"
[dependencies]
fifo = { path = "vendor/queue", package = "queue_ip", version = "1.0.0" }
[ip]
files = ["top.sv"]
"#;
const QUEUE: &str = r#"schema_version = 1
[project]
name = "queue_ip"
version = "1.0.0"
exports = ["core"]
[paths]
workspace_roots = ["src"]
[dependencies]
inner = { path = "../bits", package = "bitlib", version = "2.0.0" }
[ip]
files = ["rtl/vendor.sv", "binding.json"]
"#;
const BITS: &str = "[project]\nname='bitlib'\nversion='2.0.0'\n";
const TOP: &str = "use fifo.core.Forward\ncell Top(x: in Bit) -> y: Bit {\n    let q = place Forward(x: x)\n    y := q\n}\n";
const CORE: &str = r#"use helper.Buffer
use inner.logic.Invert
cell Forward(x: in Bit) -> y: Bit {
    let a = place Buffer(x: x)
    let b = place Invert(x: a)
    y := b
}
"#;

fn fixture(dir: &TempDir) -> PathBuf {
    dir.write("top.syl", TOP);
    dir.write("top.sv", "module Root; endmodule\n");
    dir.write("vendor/queue/syl.toml", QUEUE);
    dir.write("vendor/queue/src/core.syl", CORE);
    dir.write(
        "vendor/queue/src/helper.syl",
        "cell Buffer(x: in Bit) -> y: Bit { y := x }\n",
    );
    // Explicit exports restrict external imports and unreferenced files stay lazy.
    dir.write("vendor/queue/src/broken.syl", "invalid Syl\n");
    dir.write("vendor/queue/rtl/vendor.sv", "module Vendor; endmodule\n");
    dir.write("vendor/queue/binding.json", "{}\n");
    dir.write("vendor/bits/syl.toml", BITS);
    dir.write(
        "vendor/bits/logic.syl",
        "cell Invert(x: in Bit) -> y: Bit { y := not x }\n",
    );
    dir.write("syl.toml", ROOT)
}

fn clean(snapshot: &AnalysisSnapshot) {
    assert!(
        snapshot.diagnostics().is_empty(),
        "{:?}",
        snapshot.diagnostics()
    );
    let diagnostics = snapshot.semantic_diagnostics();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(snapshot.hwir().is_some());
}

#[test]
fn tracking_exposes_resolved_watch_paths_without_accepting_or_updating_a_stale_lock() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    let valid = ProjectManifest::update_lockfile(&path).unwrap();
    let lock = fs::read(dir.0.join("syl.lock")).unwrap();
    dir.write("vendor/queue/rtl/vendor.sv", "changed");
    let mut observed = false;
    let error = ProjectManifest::load_tracking_inputs(&path, |roots, ip| {
        assert_eq!(roots, valid.dependency_roots());
        assert_eq!(ip, valid.ip_files());
        observed = true;
    })
    .unwrap_err();
    assert!(observed);
    assert_eq!(error.dependency_code(), Some("E_DEPENDENCY_LOCK"));
    assert_eq!(fs::read(dir.0.join("syl.lock")).unwrap(), lock);

    dir.write("vendor/queue/rtl/vendor.sv", "module Vendor; endmodule\n");
    let repaired = ProjectManifest::load_tracking_inputs(&path, |_, _| {}).unwrap();
    assert_eq!(repaired, valid);
    dir.write("syl.toml", "[broken");
    assert!(
        ProjectManifest::load_tracking_inputs(&path, |_, _| {
            panic!("unresolved manifest must not provide watch paths")
        })
        .is_err()
    );
}

#[test]
fn aliased_transitive_and_local_imports_bind_real_cells_and_preserve_source_paths() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    let manifest = ProjectManifest::update_lockfile(&path).unwrap();
    let resolver = ImportResolver::new(manifest.to_project_config());
    let parts = |s: &str| s.split('.').map(String::from).collect::<Vec<_>>();
    assert_eq!(
        resolver.resolve_use(&parts("fifo.core.Forward"), |_| false),
        Some(dir.0.join("vendor/queue/src/core.syl"))
    );
    for hidden in [
        "queue_ip.core.Forward",
        "bitlib.logic.Invert",
        "fifo.helper.Buffer",
        "vendor.bits.logic.Invert",
    ] {
        assert_eq!(
            resolver.resolve_use(&parts(hidden), |_| false),
            None,
            "{hidden}"
        );
    }
    let mut host = AnalysisHost::from_manifest(&manifest).unwrap();
    let snapshot = host.load(manifest.workspace_roots()).unwrap();
    clean(&snapshot);
    assert_eq!(snapshot.files().len(), 4);
    assert_eq!(snapshot.workspace().roots(), [dir.0.join("top.syl")]);
    let file = |name| {
        snapshot
            .file_by_uri(&DocumentUri::from_file_path(&dir.0.join(name)))
            .unwrap()
    };
    let top = file("top.syl");
    let core = file("vendor/queue/src/core.syl");
    let bit = file("vendor/bits/logic.syl");
    let helper = file("vendor/queue/src/helper.syl");
    assert_eq!(core.module_path(), ["queue_ip", "core"]);
    assert_eq!(top.dependency_modules(), [parts("fifo.core")]);
    assert_eq!(
        top.dependency_source(&parts("fifo.core")),
        Some((core.path().unwrap(), CORE))
    );
    for hidden in ["fifo.helper", "bitlib.logic", "queue_ip.core"] {
        assert_eq!(top.dependency_source(&parts(hidden)), None);
    }
    assert_eq!(top.import_path_for(core), Some(parts("fifo.core")));
    assert_eq!(top.import_path_for(bit), None);
    assert_eq!(top.import_path_for(helper), None);
    assert_eq!(core.import_path_for(bit), Some(parts("inner.logic")));
    assert_eq!(core.import_path_for(helper), Some(parts("helper")));
    assert_eq!(core.import_path_for(top), None);
    assert!(
        matches!(&top.ast().items[0], Item::Use(item) if item.path == parts("fifo.core.Forward"))
    );
    let stages = snapshot
        .package_stage_diagnostics_with_token(top.uri(), &CancellationToken::new())
        .unwrap()
        .unwrap();
    assert!(stages.hir().is_empty(), "{:?}", stages.hir());
    assert!(stages.tir().is_empty(), "{:?}", stages.tir());
}

#[test]
fn lock_is_relocatable_offline_and_guarded_against_source_and_ip_drift() {
    let dir = TempDir::new();
    let manifest = fixture(&dir);
    let lock = dir.0.join("syl.lock");
    let missing = ProjectManifest::load(&manifest).unwrap_err();
    assert!(matches!(missing, ProjectError::DependencyLock { .. }));
    assert!(!lock.exists());
    let updated = ProjectManifest::update_lockfile(&manifest).unwrap();
    let text = fs::read_to_string(&lock).unwrap();
    assert!(!text.contains(dir.0.to_str().unwrap()));
    assert_eq!(updated, ProjectManifest::load(&manifest).unwrap());
    assert_eq!(updated.ip_files().len(), 3);
    assert!(updated.dependency_inputs().contains(&lock));
    assert!(
        updated
            .dependency_inputs()
            .contains(&dir.0.join("vendor/queue/src/broken.syl"))
    );
    let pins = updated.dependency_lock();
    assert_eq!(pins.packages[0].name, "bitlib");
    assert_eq!(pins.packages[1].name, "queue_ip");
    assert_eq!(pins.packages[1].dependencies["inner"], "bitlib");
    assert_eq!(pins.packages[1].ip_files["binding.json"].len(), 64);
    let moved = TempDir::new();
    let other = fixture(&moved);
    // A checkout with automatic CRLF conversion must also be updatable.
    moved.write("syl.lock", &text.replace('\n', "\r\n"));
    assert_eq!(
        ProjectManifest::load(&other).unwrap().dependency_lock(),
        pins
    );
    for path in [&other, &manifest] {
        ProjectManifest::update_lockfile(path).unwrap();
        assert_eq!(
            fs::read_to_string(path.parent().unwrap().join("syl.lock")).unwrap(),
            text
        );
    }
    for name in [
        "top.sv",
        "vendor/queue/src/broken.syl",
        "vendor/bits/logic.syl",
        "vendor/queue/binding.json",
        "vendor/queue/rtl/vendor.sv",
        "vendor/bits/syl.toml",
    ] {
        let old = fs::read_to_string(dir.0.join(name)).unwrap();
        dir.write(name, &format!("{old}\n"));
        let drift = ProjectManifest::load(&manifest).unwrap_err();
        assert!(
            matches!(drift, ProjectError::DependencyLock { .. }),
            "{drift}"
        );
        assert!(
            drift.to_string().contains(name.rsplit('/').next().unwrap()),
            "{drift}"
        );
        assert_eq!(fs::read_to_string(&lock).unwrap(), text);
        dir.write(name, &old);
    }
    dir.write("vendor/bits/extra.syl", "");
    assert!(ProjectManifest::load(&manifest).is_err());
    ProjectManifest::update_lockfile(&manifest).unwrap();
    assert_ne!(fs::read_to_string(&lock).unwrap(), text);
    dir.write("syl.toml", "schema_version = 1\n");
    assert!(ProjectManifest::load(&manifest).is_err());
    ProjectManifest::update_lockfile(&manifest).unwrap();
    assert!(
        ProjectManifest::load(&manifest)
            .unwrap()
            .dependency_lock()
            .packages
            .is_empty()
    );
}

#[test]
fn stale_config_rechecks_locked_source_before_compilation() {
    let dir = TempDir::new();
    let manifest = ProjectManifest::update_lockfile(&fixture(&dir)).unwrap();
    let mut host = AnalysisHost::from_manifest(&manifest).unwrap();
    dir.write("vendor/bits/logic.syl", "");
    assert!(matches!(
        host.load(manifest.workspace_roots()),
        Err(ProjectError::DependencyLock { .. })
    ));
}

#[test]
fn reconfiguration_invalidates_alias_binding_and_preserves_frozen_snapshot_and_overlays() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    let manifest = ProjectManifest::update_lockfile(&path).unwrap();
    let mut host = AnalysisHost::from_manifest(&manifest).unwrap();
    let uri = DocumentUri::from_file_path(&dir.0.join("top.syl"));
    host.open_document(uri.clone(), TOP.into(), DocumentVersion::new(2));
    let first = host.load(manifest.workspace_roots()).unwrap();
    dir.write("syl.toml", &ROOT.replace("fifo =", "renamed ="));
    let next = ProjectManifest::update_lockfile(&path).unwrap();
    host.apply_manifest(&next).unwrap();
    let second = host.snapshot().unwrap();
    assert_eq!(
        second.diagnostics()[0].code.as_deref(),
        Some("E_IMPORT_RESOLVE")
    );
    assert_eq!(host.overlay(&uri).unwrap().version().get(), 2);
    clean(&first);
    host.update_document(&uri, TOP.replace("fifo.", "renamed."))
        .unwrap();
    clean(&host.snapshot().unwrap());
}

#[test]
fn already_loaded_private_and_transitive_modules_stay_invisible() {
    let dir = TempDir::new();
    let manifest = ProjectManifest::update_lockfile(&fixture(&dir)).unwrap();
    let mut host = AnalysisHost::from_manifest(&manifest).unwrap();
    for hidden in [
        "fifo.helper.Buffer",
        "bitlib.logic.Invert",
        "queue_ip.core.Forward",
    ] {
        dir.write("top.syl", &format!("use {hidden}\n{TOP}"));
        let snapshot = host.load(manifest.workspace_roots()).unwrap();
        assert_eq!(snapshot.files().len(), 4);
        assert_eq!(
            snapshot.diagnostics()[0].code.as_deref(),
            Some("E_IMPORT_VISIBILITY")
        );
        assert!(snapshot.hwir().is_none());
    }
}

#[test]
fn graph_reports_cycles_conflicting_revisions_and_unsatisfied_pins_without_modifying_lock() {
    let dir = TempDir::new();
    let manifest = fixture(&dir);
    ProjectManifest::update_lockfile(&manifest).unwrap();
    let lock = fs::read(dir.0.join("syl.lock")).unwrap();
    dir.write(
        "vendor/bits/syl.toml",
        &format!("schema_version=1\n{BITS}[dependencies]\nqueue_ip={{path='../queue'}}\n"),
    );
    let cycle = ProjectManifest::update_lockfile(&manifest).unwrap_err();
    assert!(
        matches!(cycle, ProjectError::DependencyCycle { ref chain }
        if chain == "queue_ip -> bitlib -> queue_ip"),
        "{cycle}"
    );
    dir.write("vendor/bits/syl.toml", BITS);
    dir.write("vendor/other/syl.toml", &BITS.replace("2.0.0", "2.1.0"));
    dir.write(
        "syl.toml",
        &ROOT.replace(
            "[ip]",
            "second={path='vendor/other',package='bitlib'}\n[ip]",
        ),
    );
    let conflict = ProjectManifest::update_lockfile(&manifest).unwrap_err();
    assert!(
        matches!(conflict, ProjectError::DependencyConflict { ref name, .. } if name == "bitlib"),
        "{conflict}"
    );
    assert!(conflict.to_string().contains("other"));
    dir.write("syl.toml", &ROOT.replace("1.0.0", "1.1.0"));
    let pin = ProjectManifest::update_lockfile(&manifest).unwrap_err();
    assert!(pin.to_string().contains("required 1.1.0 and found 1.0.0"));
    assert_eq!(lock, fs::read(dir.0.join("syl.lock")).unwrap());
}

#[test]
fn shared_transitive_package_with_two_declaring_aliases_is_locked_once() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    dir.write(
        "syl.toml",
        &ROOT.replace(
            "[ip]",
            "other={path='vendor/queue/../bits',package='bitlib'}\n[ip]",
        ),
    );
    dir.write("top.syl", &format!("use other.logic.Invert\n{TOP}"));
    let manifest = ProjectManifest::update_lockfile(&path).unwrap();
    assert_eq!(manifest.dependency_lock().packages.len(), 2);
    let snapshot = AnalysisHost::from_manifest(&manifest)
        .unwrap()
        .load(manifest.workspace_roots())
        .unwrap();
    clean(&snapshot);
    assert_eq!(snapshot.files().len(), 4);
}

#[test]
fn reject_invalid_schema_untrusted_paths_duplicate_modules_and_unknown_fields() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    for source in [
        ROOT.replace("schema_version = 1", ""),
        ROOT.replace("schema_version = 1", "schema_version = 2"),
        ROOT.replace("fifo =", "std ="),
        ROOT.replace("fifo =", "bad-alias ="),
        ROOT.replace("fifo =", "const ="),
        ROOT.replace("1.0.0", "^1"),
        ROOT.replace("vendor/queue", "   "),
        ROOT.replace("vendor/queue", "/abs/path"),
        ROOT.replace("vendor/queue", "C:/host/path"),
        ROOT.replace("vendor/queue", "wrong/path"),
        ROOT.replace("path =", "script = 'untrusted', path ="),
        ROOT.replace("queue_ip", "wrong_name"),
        ROOT.replace("top.sv", "../outside.sv"),
    ] {
        dir.write("syl.toml", &source);
        assert!(ProjectManifest::update_lockfile(&path).is_err(), "{source}");
    }
    dir.write("syl.toml", ROOT);
    dir.write("vendor/queue/additional/core.syl", CORE);
    for source in [
        QUEUE.replace("1.0.0", "invalid"),
        QUEUE.replace("name =", "other ="),
        QUEUE.replace("exports = [\"core\"]", "exports = ['missing']"),
        QUEUE.replace("exports = [\"core\"]", "exports = ['core','core']"),
        QUEUE.replace("[paths]", "[paths]\nopaque_summaries=['binding.json']"),
        QUEUE.replace("[paths]", "[paths]\npackage_roots=['../bits']"),
        QUEUE.replace("[paths]", "[paths]\nstd_roots=['.']"),
        QUEUE.replace("[\"src\"]", "['src','additional']"),
        QUEUE.replace("[\"src\"]", "['../bits']"),
        QUEUE.replace("rtl/vendor.sv", "src/helper.syl"),
    ] {
        dir.write("vendor/queue/syl.toml", &source);
        assert!(ProjectManifest::update_lockfile(&path).is_err(), "{source}");
    }
    assert!(!dir.0.join("syl.lock").exists());
}

#[test]
fn never_replaces_an_unrelated_or_unsupported_lockfile() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    let lock = dir.write("syl.lock", "unrelated data\n");
    assert!(ProjectManifest::update_lockfile(&path).is_err());
    assert_eq!(fs::read_to_string(&lock).unwrap(), "unrelated data\n");
    fs::remove_file(&lock).unwrap();
    ProjectManifest::update_lockfile(&path).unwrap();
    let text = fs::read_to_string(&lock)
        .unwrap()
        .replace("schema_version = 1", "schema_version = 8");
    dir.write("syl.lock", &text);
    assert!(ProjectManifest::update_lockfile(&path).is_err());
    assert_eq!(fs::read_to_string(&lock).unwrap(), text);
}

#[cfg(unix)]
#[test]
fn reject_symlinked_sources_and_lockfile_aliases() {
    use std::os::unix::fs::symlink;
    let dir = TempDir::new();
    let path = fixture(&dir);
    let target = dir.write("saved", "preserve\n");
    let lock = dir.0.join("syl.lock");
    symlink(&target, &lock).unwrap();
    assert!(ProjectManifest::update_lockfile(&path).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "preserve\n");
    fs::remove_file(&lock).unwrap();
    symlink(dir.0.join("absent"), &lock).unwrap();
    assert!(ProjectManifest::update_lockfile(&path).is_err());
    assert!(!dir.0.join("absent").exists());
    fs::remove_file(&lock).unwrap();
    ProjectManifest::update_lockfile(&path).unwrap();
    fs::hard_link(&lock, dir.0.join("lock-alias")).unwrap();
    assert!(ProjectManifest::update_lockfile(&path).is_err());
    fs::remove_file(dir.0.join("lock-alias")).unwrap();
    symlink(&target, dir.0.join("vendor/bits/symlink.syl")).unwrap();
    assert!(ProjectManifest::update_lockfile(&path).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "preserve\n");
}

#[test]
fn nested_dependencies_are_pruned_even_with_default_workspace_roots() {
    let dir = TempDir::new();
    dir.write("vendor/bits/syl.toml", BITS);
    dir.write(
        "vendor/bits/logic.syl",
        "cell Invert(x: in Bit) -> y: Bit { y := not x }\n",
    );
    dir.write("vendor/syl.toml", "schema_version=1\n[project]\nname='outer'\nversion='0.1.0'\n[dependencies]\nbitlib={path='bits'}\n");
    dir.write("vendor/helper.syl", "use bitlib.logic.Invert\n");
    let path = dir.write(
        "syl.toml",
        "schema_version=1\n[dependencies]\nouter={path='vendor'}\n",
    );
    let manifest = ProjectManifest::update_lockfile(&path).unwrap();
    let outer = &manifest.dependency_lock().packages[1];
    assert_eq!(outer.name, "outer");
    assert_eq!(outer.exports, ["helper"]);
    assert_eq!(outer.files.len(), 2);
}

#[test]
fn active_ancestor_revision_cannot_be_replaced_while_resolving_a_child() {
    let dir = TempDir::new();
    let path = fixture(&dir);
    dir.write(
        "vendor/replacement/syl.toml",
        &QUEUE.replace("1.0.0", "1.1.0"),
    );
    dir.write(
        "vendor/bits/syl.toml",
        &format!("schema_version=1\n{BITS}[dependencies]\nqueue_ip={{path='../replacement'}}\n"),
    );
    assert!(matches!(ProjectManifest::update_lockfile(&path),
        Err(ProjectError::DependencyConflict { name, .. }) if name == "queue_ip"));
}

#[test]
fn locked_project_loads_and_elaborates_entirely_from_an_explicit_vfs() {
    use crate::{ProjectResolver, manifest::tests::TestVfs};
    let dir = TempDir::new();
    let path = fixture(&dir);
    let manifest = ProjectManifest::update_lockfile(&path).unwrap();
    let mut vfs = TestVfs::default();
    let virtual_root = dir.0.join("virtual-copy");
    for file in manifest
        .dependency_inputs()
        .iter()
        .chain([&path, &dir.0.join("top.syl")])
    {
        let relative = file.strip_prefix(&dir.0).unwrap();
        vfs.files.insert(
            virtual_root.join(relative),
            fs::read_to_string(file).unwrap(),
        );
    }
    let loaded = ProjectManifest::load_with_vfs(&virtual_root.join("syl.toml"), &vfs).unwrap();
    assert_eq!(loaded.dependency_lock(), manifest.dependency_lock());
    let project = ProjectResolver::with_vfs(loaded.to_project_config(), vfs)
        .load_paths(vec![virtual_root.join("top.syl")])
        .unwrap();
    clean(project.snapshot());
    assert!(!virtual_root.exists());
}

#[test]
fn ip_only_packages_lock_binary_payloads_without_interpreting_them() {
    let dir = TempDir::new();
    let path = dir.write(
        "syl.toml",
        "schema_version=1\n[dependencies]\nrom={path='rom'}\n",
    );
    dir.write("rom/syl.toml", "schema_version=1\n[project]\nname='rom'\nversion='1.0.0'\n[paths]\nworkspace_roots=[]\n[ip]\nfiles=['init.bin']\n");
    let blob = dir.0.join("rom/init.bin");
    fs::write(&blob, [0xff, 0, 0x01]).unwrap();
    let manifest = ProjectManifest::update_lockfile(&path).unwrap();
    assert_eq!(manifest.ip_files(), std::slice::from_ref(&blob));
    assert!(ProjectManifest::load(&path).is_ok());
    fs::write(&blob, [0xff, 0, 0x02]).unwrap();
    assert!(matches!(
        ProjectManifest::load(&path),
        Err(ProjectError::DependencyLock { .. })
    ));
}
