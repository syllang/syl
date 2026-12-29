use super::*;

#[test]
fn windows_requires_a_file_index_and_keeps_the_volume_in_the_key() {
    let file = Path::new("vendor.sv");
    let err = windows_key(file, 123, 0).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    assert!(err.to_string().contains("vendor.sv"));
    assert_ne!(
        windows_key(file, 123, 42).unwrap(),
        windows_key(file, 456, 42).unwrap()
    );
}

#[cfg(any(unix, windows))]
#[test]
fn opened_file_retains_its_identity_across_path_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("design.sv");
    let old = dir.path().join("old.sv");
    let file = fs::File::create_new(&path).unwrap();
    let original = FileIdentity::at(&path).unwrap();
    fs::rename(&path, old).unwrap();
    fs::write(&path, "replacement").unwrap();
    assert_eq!(FileIdentity::opened(&path, &file).unwrap(), original);
    assert_ne!(FileIdentity::at(&path).unwrap(), original);
}
