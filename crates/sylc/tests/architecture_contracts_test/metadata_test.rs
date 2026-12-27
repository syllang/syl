//! Use Cargo's package identities even for aliases, inherited dependencies,
//! optional features and targets other than the machine running this test.
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
    sync::OnceLock,
};

pub(super) type Workspace = BTreeMap<String, Member>;

#[derive(Default)]
pub(super) struct Member {
    /// Cargo reports an empty registry list for `publish = false`.
    pub private: bool,
    pub normal: BTreeSet<String>,
    /// Directly available on every target without enabling a feature.
    pub required: BTreeSet<String>,
    pub dev: BTreeSet<String>,
    pub build: BTreeSet<String>,
}

pub(super) fn workspace() -> &'static Workspace {
    static PACKAGES: OnceLock<Workspace> = OnceLock::new();
    PACKAGES.get_or_init(|| read(&super::workspace_root()))
}

pub(super) fn read(root: &Path) -> Workspace {
    #[derive(Deserialize)]
    struct Metadata {
        packages: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        publish: Option<Vec<String>>,
        dependencies: Vec<Dependency>,
    }
    #[derive(Deserialize)]
    struct Dependency {
        name: String,
        kind: Option<String>,
        optional: bool,
        target: Option<String>,
    }

    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version=1",
            "--offline",
            "--no-deps",
            "--locked",
        ])
        .current_dir(root)
        .output()
        .expect("run cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed in {}: {}",
        root.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Metadata = serde_json::from_slice(&output.stdout).expect("Cargo metadata v1");
    let mut packages = Workspace::new();
    for package in metadata.packages {
        let mut deps = Member {
            private: package
                .publish
                .is_some_and(|registries| registries.is_empty()),
            ..Member::default()
        };
        for dependency in package.dependencies {
            let names = match dependency.kind.as_deref() {
                None => {
                    if dependency.target.is_none() && !dependency.optional {
                        deps.required.insert(dependency.name.clone());
                    }
                    &mut deps.normal
                }
                Some("dev") => &mut deps.dev,
                Some("build") => &mut deps.build,
                Some(kind) => panic!("unknown dependency kind {kind} for {}", package.name),
            };
            names.insert(dependency.name);
        }
        packages.insert(package.name, deps);
    }
    packages
}
