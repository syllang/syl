use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn tool_workspace_is_private_and_removes_child_artifacts() {
    let dir = super::create("sylc-test-").unwrap();
    let path = dir.path().to_owned();
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0);
    fs::write(path.join("staged.sv"), "module M; endmodule").unwrap();
    drop(dir);
    assert!(!path.try_exists().unwrap());
}
