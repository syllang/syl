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

fn extracted_root() -> StdRoot {
    let dir = StdRoot::unpack().unwrap();
    StdRoot {
        selected: Some(SelectedRoot::Embedded(dir.path().canonicalize().unwrap())),
        embedded: Some(dir),
    }
}

#[test]
fn embedded_artifacts_are_stable_across_temporary_directories() {
    let first = extracted_root();
    let second = extracted_root();
    assert_ne!(first.path(), second.path());
    for &(name, text) in EMBEDDED {
        let from = |root: &StdRoot| {
            let path = root.path().unwrap().join(name);
            let document = SourceDocument::from_disk(path, text.into());
            root.embedded_source(&document).unwrap()
        };
        let asset = from(&first);
        assert_eq!(asset.text, text);
        assert_eq!(asset.uri, from(&second).uri);
        let uri = Url::parse(&asset.uri).unwrap();
        assert_eq!(uri.scheme(), "syl-std");
        assert!(uri.host().is_none());
        let mut parts = uri.path_segments().unwrap();
        let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
        assert_eq!(parts.next(), Some(hash.as_str()));
        assert_eq!(parts.collect::<PathBuf>(), PathBuf::from(name));
    }
}

#[test]
fn only_unmodified_bundled_files_can_be_exported() {
    use crate::DocumentVersion;

    let mut root = extracted_root();
    let (name, text) = EMBEDDED[0];
    let path = root.path().unwrap().join(name);
    let document = SourceDocument::from_disk(path.clone(), text.into());
    let altered = SourceDocument::from_disk(path.clone(), "private contents".into());
    assert!(root.embedded_source(&altered).is_none());
    for contents in [text, "private editor contents"] {
        let overlay = SourceDocument::from_overlay(
            document.uri().clone(),
            contents.into(),
            DocumentVersion::new(1),
            Some(path.clone()),
        );
        assert!(root.embedded_source(&overlay).is_none());
    }
    let unrelated = extracted_root();
    assert!(unrelated.embedded_source(&document).is_none());
    // An explicit installation with identical bytes still belongs to the user.
    root.selected = Some(SelectedRoot::Installed(root.path().unwrap().into()));
    assert!(root.embedded_source(&document).is_none());
    root.refresh(&ProjectConfig::new().with_no_std(true));
    assert!(root.embedded_source(&document).is_none());
}
