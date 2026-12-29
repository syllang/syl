use crate::{AnalysisHost, GitDependency, ProjectError, ProjectManifest, manifest::tests::TempDir};
use std::{cell::Cell, fs, path::PathBuf};

const ORIGIN: &str = "https://example.invalid/vendor/queue.git";
const REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEXT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PACKAGE: &str = "schema_version=1\n[project]\nname='queue'\nversion='1.0.0'\n";
const CORE: &str = "use bits.wire.Flag\nbundle Packet { flag: Flag }\n";

fn manifest(dir: &TempDir, spec: &str) -> PathBuf {
    dir.write(
        "syl.toml",
        &format!("schema_version=1\n[dependencies]\nfifo={{package='queue', {spec}}}\n"),
    )
}

fn install(pin: &GitDependency) -> Result<(), ProjectError> {
    assert_eq!(pin.package, "queue");
    assert_eq!(pin.git, ORIGIN);
    assert_eq!(pin.rev, REV);
    assert!(pin.local_repository.is_none());
    assert!(pin.destination.parent().unwrap().ends_with(".syl/deps"));
    fs::create_dir_all(pin.destination.join("vendor/bits")).unwrap();
    fs::write(
        pin.destination.join("syl.toml"),
        format!("{PACKAGE}[dependencies]\nbits={{path='vendor/bits'}}\n"),
    )
    .unwrap();
    fs::write(pin.destination.join("core.syl"), CORE).unwrap();
    fs::write(
        pin.destination.join("vendor/bits/syl.toml"),
        "[project]\nname='bits'\nversion='1.0.0'\n",
    )
    .unwrap();
    fs::write(
        pin.destination.join("vendor/bits/wire.syl"),
        "bundle Flag { data: Bit }\n",
    )
    .unwrap();
    Ok(())
}

fn unexpected(pin: &GitDependency) -> Result<(), ProjectError> {
    panic!("unexpected transport request for {pin:?}")
}

#[test]
fn fetching_requires_reviewed_pins_while_loading_is_transport_free() {
    let dir = TempDir::new();
    let lock = dir.0.join("syl.lock");
    let path = manifest(
        &dir,
        &format!("git='{ORIGIN}', rev='{}'", REV.to_uppercase()),
    );
    let top = dir.write(
        "top.syl",
        "use fifo.core.Packet\ncell Top(i: in Packet) {}\n",
    );
    dir.write(".syl/deps/old/unused.syl", "bad source");
    assert!(matches!(
        ProjectManifest::fetch_dependencies(&path, unexpected),
        Err(ProjectError::DependencyLock { .. })
    ));
    assert!(matches!(
        ProjectManifest::update_lockfile(&path),
        Err(ProjectError::DependencyFetch { .. })
    ));
    assert!(!lock.exists());
    let updated = ProjectManifest::update_lockfile_with(&path, install).unwrap();
    let lock_bytes = fs::read(&lock).unwrap();
    let graph = updated.dependency_lock();
    assert_eq!(graph.packages.len(), 2);
    for package in &graph.packages {
        assert_eq!(package.git.as_deref(), Some(ORIGIN));
        assert_eq!(package.rev.as_deref(), Some(REV));
        assert!(package.path.starts_with(".syl/deps/"));
    }
    let snapshot = AnalysisHost::from_manifest(&updated)
        .unwrap()
        .load(updated.workspace_roots())
        .unwrap();
    assert_eq!(snapshot.workspace().roots(), [top]);
    assert!(snapshot.diagnostics().is_empty());
    assert!(snapshot.semantic_diagnostics().is_empty());
    ProjectManifest::load(&path).unwrap();
    ProjectManifest::fetch_dependencies(&path, unexpected).unwrap();
    ProjectManifest::update_lockfile_with(&path, unexpected).unwrap();
    ProjectManifest::update_lockfile(&path).unwrap();
    let cache = dir.0.join(&graph.packages[1].path);
    fs::rename(&cache, dir.0.join(".syl/deps/older")).unwrap();
    assert!(matches!(
        ProjectManifest::load(&path),
        Err(ProjectError::DependencyFetch { .. })
    ));
    ProjectManifest::fetch_dependencies(&path, install).unwrap();
    assert_eq!(fs::read(&lock).unwrap(), lock_bytes);
    for spec in [
        format!("git='{ORIGIN}', rev='{NEXT}'"),
        format!("git='https://example.invalid/elsewhere', rev='{REV}'"),
    ] {
        manifest(&dir, &spec);
        assert!(matches!(
            ProjectManifest::fetch_dependencies(&path, unexpected),
            Err(ProjectError::DependencyLock { .. })
        ));
        assert_eq!(fs::read(&lock).unwrap(), lock_bytes);
    }
}

#[test]
fn updating_a_modified_pin_never_blesses_local_edits_or_follows_new_edges() {
    let dir = TempDir::new();
    let path = manifest(&dir, &format!("git='{ORIGIN}', rev='{REV}'"));
    let project = ProjectManifest::update_lockfile_with(&path, install).unwrap();
    let root = dir.0.join(&project.dependency_lock().packages[1].path);
    let lock = dir.0.join("syl.lock");
    let saved = fs::read(&lock).unwrap();
    for (file, content) in [
        ("core.syl", "bundle Broken { b: Bit }\n".to_string()),
        ("vendor/bits/wire.syl", "bundle Flag { z: Bit }\n".into()),
        (
            "syl.toml",
            format!(
                "{PACKAGE}[dependencies]\nextra={{git='https://example.invalid/extra', rev='{NEXT}'}}\n"
            ),
        ),
    ] {
        let file = root.join(file);
        let old = fs::read(&file).unwrap();
        fs::write(&file, &content).unwrap();
        let error = ProjectManifest::update_lockfile_with(&path, unexpected).unwrap_err();
        assert!(
            matches!(error, ProjectError::DependencyLock { .. }),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), content);
        assert_eq!(fs::read(&lock).unwrap(), saved);
        fs::write(&file, old).unwrap();
    }
    ProjectManifest::load(&path).unwrap();
}

#[test]
fn git_sources_require_full_pins_and_credential_free_safe_urls() {
    let dir = TempDir::new();
    for spec in [
        format!("git='{ORIGIN}'"),
        format!("rev='{REV}'"),
        format!("git='{ORIGIN}',rev='main'"),
        format!("git='{ORIGIN}',rev='abcdef0'"),
        format!("git='{ORIGIN}',rev='{}'", "z".repeat(40)),
        format!("path='.',git='{ORIGIN}',rev='{REV}'"),
        format!("git='http://example.invalid/vendor',rev='{REV}'"),
        format!("git='https://me:secret@example.invalid/vendor',rev='{REV}'"),
        format!("git='https://example.invalid/vendor?token=secret',rev='{REV}'"),
        format!("git='ssh://example.invalid/vendor',rev='{REV}'"),
        format!("git='ext::invalid',rev='{REV}'"),
        format!("git='file:///absolute',rev='{REV}'"),
        format!("git='file:C:/absolute',rev='{REV}'"),
    ] {
        let path = manifest(&dir, &spec);
        let error = ProjectManifest::update_lockfile_with(&path, unexpected).unwrap_err();
        assert!(matches!(error, ProjectError::Dependency { .. }), "{error}");
        assert!(!error.to_string().contains("secret"));
    }
    assert!(!dir.0.join("syl.lock").exists());
    assert!(!dir.0.join(".syl").exists());
}

#[test]
fn conflicts_name_both_git_revisions_and_do_not_fetch_the_second() {
    let dir = TempDir::new();
    let path = dir.write("syl.toml", &format!(
        "schema_version=1\n[dependencies]\na={{package='queue', git='{ORIGIN}', rev='{REV}'}}\nb={{package='queue', git='{ORIGIN}', rev='{NEXT}'}}\n"
    ));
    let calls = Cell::new(0);
    let error = ProjectManifest::update_lockfile_with(&path, |pin| {
        calls.set(calls.get() + 1);
        install(pin)
    })
    .unwrap_err();
    assert_eq!(calls.get(), 1);
    assert!(matches!(error, ProjectError::DependencyConflict { .. }));
    assert!(error.to_string().contains(REV));
    assert!(error.to_string().contains(NEXT));
    assert!(!dir.0.join("syl.lock").exists());
}

#[test]
fn git_packages_cannot_request_local_repositories_or_escape_their_snapshot() {
    for spec in [
        format!("git='file:../other',rev='{REV}'"),
        "path='..'".into(),
    ] {
        let dir = TempDir::new();
        let path = manifest(&dir, &format!("git='{ORIGIN}', rev='{REV}'"));
        let error = ProjectManifest::update_lockfile_with(&path, |pin| {
            install(pin)?;
            fs::write(
                pin.destination.join("syl.toml"),
                format!("{PACKAGE}[dependencies]\nother={{{spec}}}\n"),
            )
            .unwrap();
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(error, ProjectError::Dependency { .. }), "{error}");
        assert!(!dir.0.join("syl.lock").exists());
    }
}

#[test]
fn concurrent_edits_during_acquisition_are_never_overwritten() {
    for edit in ["existing lock", "new lock", "root manifest"] {
        let dir = TempDir::new();
        let path = dir.write("syl.toml", "schema_version=1\n[ip]\nfiles=['data.bin']\n");
        dir.write("data.bin", "test");
        ProjectManifest::update_lockfile(&path).unwrap();
        let lock = dir.0.join("syl.lock");
        let original = fs::read_to_string(&lock).unwrap();
        let changed = format!("{original}\n# generated by another update\n");
        if edit == "new lock" {
            fs::rename(&lock, dir.0.join("older.lock")).unwrap();
        }
        manifest(&dir, &format!("git='{ORIGIN}', rev='{REV}'"));
        let result = ProjectManifest::update_lockfile_with(&path, |pin| {
            install(pin)?;
            if edit == "root manifest" {
                dir.write("syl.toml", "schema_version=1\n");
            } else {
                dir.write("syl.lock", &changed);
            }
            Ok(())
        });
        assert!(
            matches!(result, Err(ProjectError::DependencyLock { .. })),
            "{edit} should interrupt the update"
        );
        let expected = if edit == "root manifest" {
            original
        } else {
            changed
        };
        assert_eq!(fs::read_to_string(&lock).unwrap(), expected, "{edit}");
    }
}
