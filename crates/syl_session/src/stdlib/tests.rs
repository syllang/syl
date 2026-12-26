use super::*;

#[test]
fn extracted_snapshot_preserves_each_embedded_module_and_cleans_up() {
    assert!(!EMBEDDED.is_empty());
    let root = StdRoot::unpack().unwrap();
    let path = root.path().to_owned();
    for (name, text) in EMBEDDED {
        assert_eq!(
            fs::read_to_string(path.join(name)).unwrap(),
            *text,
            "{name}"
        );
    }
    drop(root);
    assert!(!path.exists());
}
