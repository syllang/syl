// Cargo packages follow the std symlink, so released crates carry the same
// snapshot as repository builds. Discover new modules without a manual list.
use std::{env, fs, path::Path};

fn collect(root: &Path, dir: &Path, files: &mut Vec<String>) {
    let mut paths = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect(root, &path, files);
        } else if path.extension().is_some_and(|ext| ext == "syl") {
            files.push(format!(
                "({:?}, include_str!({:?}))",
                path.strip_prefix(root).unwrap(),
                path
            ));
        }
    }
}

fn main() {
    let root = Path::new(if Path::new("std").is_dir() {
        "std"
    } else {
        "../../examples/std"
    })
    .canonicalize()
    .unwrap();
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("stdlib.rs"),
        format!("&[{}]", files.join(",\n")),
    )
    .unwrap();
}
