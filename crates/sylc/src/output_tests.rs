use super::*;

#[cfg(any(unix, windows))]
#[test]
fn output_replaced_with_an_input_after_planning_is_never_truncated() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("source.syl");
    fs::write(&input, "source").unwrap();
    for existing in [true, false] {
        let path = directory.path().join("result");
        if existing {
            fs::write(&path, "previous").unwrap();
        }
        let plan = Destination::plan(&path, std::iter::once(input.as_path())).unwrap();
        if existing {
            fs::rename(&path, directory.path().join("original")).unwrap();
        }
        fs::hard_link(&input, &path).unwrap();
        let error = plan.open().unwrap_err();
        if existing {
            assert!(matches!(error, OutputError::Changed(_)), "{error}");
        } else {
            assert!(
                matches!(error, OutputError::Io(ref err)
                if err.kind() == io::ErrorKind::AlreadyExists),
                "{error}"
            );
        }
        assert_eq!(fs::read_to_string(&input).unwrap(), "source");
        fs::remove_file(path).unwrap();
    }
    assert_eq!(
        fs::read_to_string(directory.path().join("original")).unwrap(),
        "previous"
    );
}

#[test]
fn two_missing_outputs_cannot_share_a_destination() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("generated");
    let alias = directory.path().join(".").join("generated");
    let result = write_outputs(
        vec![(file.clone(), "first"), (alias, "second")],
        std::iter::empty(),
    )
    .unwrap_err();
    assert_eq!(result.code.as_deref(), Some("E_CLI"));
    assert!(!file.exists());
}

#[cfg(any(unix, windows))]
#[test]
fn failed_output_cleanup_leaves_a_replacement_at_the_same_path_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new");
    let other = dir.path().join("other");
    let mut created = NewOutputs::default();
    for target in [&path, &other] {
        let file = fs::File::create_new(target).unwrap();
        created.record(target, &file).unwrap();
    }
    fs::rename(&path, dir.path().join("moved")).unwrap();
    fs::write(&path, "replacement").unwrap();
    drop(created);
    assert_eq!(fs::read_to_string(path).unwrap(), "replacement");
    assert!(!other.exists());
}
