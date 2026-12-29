use super::*;
use std::fs;

#[cfg(any(unix, windows))]
#[test]
fn inconsistent_aliases_and_replaced_sources_cannot_share_a_build() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vendor.sv");
    let alias = dir.path().join("alias.sv");
    fs::write(&path, "original").unwrap();
    fs::hard_link(&path, &alias).unwrap();
    let mut sources = Sources::default();
    let record = |sources: &mut Sources, path: &Path| {
        sources.intern(
            path,
            &FileIdentity::at(path).unwrap(),
            &fs::read_to_string(path).unwrap(),
        )
    };
    assert_eq!(record(&mut sources, &path).unwrap(), 0);
    fs::write(&alias, "changed").unwrap();
    let error = record(&mut sources, &alias).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E_BUILD"));
    assert!(error.message.contains("conflicting snapshots"));
    assert!(error.message.contains("vendor.sv"));
    assert!(error.message.contains("alias.sv"));

    fs::remove_file(&path).unwrap();
    fs::write(&path, "original").unwrap();
    let error = record(&mut sources, &path).unwrap_err();
    assert!(error.message.contains("SV source changed during build"));
}
