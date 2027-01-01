#[path = "architecture_contracts_test/metadata_test.rs"]
mod metadata;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[test]
fn architecture_readmes_cover_contract_sections() {
    for contract in crate_contracts() {
        if contract.readme_mentions.is_empty() {
            assert!(
                metadata::workspace()[contract.name].private,
                "only private harnesses may skip the public README contract: {}",
                contract.name
            );
            continue;
        }
        let readme_path = workspace_root()
            .join("crates")
            .join(contract.name)
            .join("README.md");
        let readme = read_text(&readme_path);

        for heading in required_readme_headings() {
            assert!(
                readme.contains(heading),
                "{} README is missing required heading {:?}",
                contract.name,
                heading
            );
        }

        for mention in contract.readme_mentions {
            assert!(
                readme.contains(mention),
                "{} README must mention {:?} to keep the contract specific",
                contract.name,
                mention
            );
        }
    }
}

fn assert_contract_coverage(
    packages: &metadata::Workspace,
    names: impl IntoIterator<Item = &'static str>,
) {
    let mut uncovered: BTreeSet<_> = packages.keys().map(String::as_str).collect();
    for name in names {
        assert!(
            uncovered.remove(name),
            "duplicate or stale workspace dependency contract for {name}"
        );
    }
    assert!(
        uncovered.is_empty(),
        "workspace members missing dependency contracts: {uncovered:?}"
    );
}

#[test]
fn architecture_manifests_match_dependency_contract() {
    let packages = metadata::workspace();
    assert_contract_coverage(
        packages,
        crate_contracts().iter().map(|contract| contract.name),
    );
    for contract in crate_contracts() {
        let package = &packages[contract.name];
        let dependencies = workspace_dependencies(&package.normal);
        let dev_dependencies = workspace_dependencies(&package.dev);
        let build_dependencies = workspace_dependencies(&package.build);
        assert!(
            build_dependencies.is_empty(),
            "{} has unregistered workspace [build-dependencies]: {build_dependencies:?}",
            contract.name
        );
        assert_eq!(
            dependencies,
            set_of(contract.dependencies),
            "{} [dependencies] drifted from the crate dependency contract",
            contract.name
        );
        assert_eq!(
            dev_dependencies,
            set_of(contract.dev_dependencies),
            "{} [dev-dependencies] drifted from the crate dependency contract",
            contract.name
        );
    }
}

#[test]
fn architecture_workspace_dependencies_stay_one_way_and_acyclic() {
    let contracts = crate_contracts();
    let mut ranks = BTreeMap::new();
    let mut graph = BTreeMap::new();

    for contract in contracts {
        ranks.insert(contract.name, contract.rank);
        let package = &metadata::workspace()[contract.name];
        let mut edges = workspace_dependencies(&package.normal);
        edges.extend(workspace_dependencies(&package.build));
        graph.insert(contract.name, edges);
    }

    for (crate_name, dependencies) in &graph {
        let rank = *ranks
            .get(crate_name)
            .unwrap_or_else(|| panic!("missing rank for {crate_name}"));
        for dependency in dependencies {
            let dependency_rank = *ranks.get(dependency.as_str()).unwrap_or_else(|| {
                panic!("missing rank for workspace dependency {crate_name} -> {dependency}")
            });
            assert!(
                rank > dependency_rank,
                "crate dependency direction violation: {crate_name} (rank {rank}) depends on {dependency} (rank {dependency_rank})"
            );
        }
    }

    let cycles = dependency_cycles(&graph);
    assert!(
        cycles.is_empty(),
        "workspace dependency graph must stay acyclic.\n{}",
        cycles.join("\n")
    );
}

#[test]
fn architecture_elab_public_surface_stays_out_of_frontend_semantic_api() {
    let elab_lib = read_text(&workspace_root().join("crates/syl_elab/src/lib.rs"));
    for forbidden in [
        "MiddleCompiler",
        "MiddleSession",
        "HirStage",
        "HirStageOutput",
        "TirStage",
        "TirStageOutput",
        "DefinitionInfo",
        "HoverInfo",
    ] {
        assert!(
            !elab_lib.contains(forbidden),
            "syl_elab public surface must not re-export {forbidden}"
        );
    }

    let elab_source = format!(
        "{}\n{}",
        read_text(&workspace_root().join("crates/syl_elab/src/pipeline/mod.rs")),
        read_text(&workspace_root().join("crates/syl_elab/src/pipeline/compiler.rs"))
    );
    for forbidden in [
        "pub struct MiddleSession",
        "pub struct HirStage",
        "pub struct TirStage",
        "pub struct DefinitionInfo",
        "pub struct HoverInfo",
        "pub fn resolve_hir",
        "pub fn check_tir",
        "pub fn completion_items_at",
        "pub fn hover_at",
        "pub fn definition_at",
    ] {
        assert!(
            !elab_source.contains(forbidden),
            "syl_elab pipeline must not publish frontend semantic API: {forbidden}"
        );
    }
    assert!(
        elab_source.contains("pub struct HardwareCompiler"),
        "syl_elab must expose a hardware compiler boundary instead of frontend stages"
    );
}

#[test]
fn architecture_session_and_query_use_sema_accessors_not_elab_stage_api() {
    let session_model =
        read_text(&workspace_root().join("crates/syl_session/src/snapshot/model.rs"));
    let session_cache = read_text(&workspace_root().join("crates/syl_session/src/query.rs"));
    let session_elab = read_text(&workspace_root().join("crates/syl_session/src/query/elab.rs"));
    let session_queries = format!("{session_cache}\n{session_elab}");
    let query_api = read_text(&workspace_root().join("crates/syl_query/src/snapshot/api.rs"));

    for forbidden in ["pub fn hir_stage", "pub fn tir_stage"] {
        assert!(
            !session_model.contains(forbidden),
            "syl_session snapshot API must not expose removed elab stage accessors: {forbidden}"
        );
    }
    assert!(
        session_model.contains("pub fn hir_analysis"),
        "syl_session snapshot should forward sema-owned HIR analysis access"
    );
    assert!(
        session_model.contains("pub fn tir_analysis"),
        "syl_session snapshot should forward sema-owned TIR analysis access"
    );

    for forbidden in ["HirStage", "TirStage", "MiddleCompiler", "TirStageOutput"] {
        assert!(
            !session_queries.contains(forbidden),
            "syl_session queries must not depend on elab frontend stage types: {forbidden}"
        );
    }
    for required in [
        "SemanticSession",
        "HirAnalysis",
        "TirAnalysis",
        "HardwareCompiler",
        "ElaborationOutput",
    ] {
        assert!(
            session_queries.contains(required),
            "syl_session queries should use the sema/elab boundary: {required}"
        );
    }

    for forbidden in ["hir_stage()", "tir_stage()", "syl_elab::", "use syl_elab"] {
        assert!(
            !query_api.contains(forbidden),
            "syl_query must not depend on elab frontend stage API: {forbidden}"
        );
    }
    for required in [
        "hir_analysis_for_uri_with_token(",
        "tir_analysis_for_uri_with_token(",
    ] {
        assert!(
            query_api.contains(required),
            "syl_query should read sema analysis through session accessors: {required}"
        );
    }
}

struct CrateContract {
    name: &'static str,
    rank: usize,
    dependencies: &'static [&'static str],
    dev_dependencies: &'static [&'static str],
    /// Empty only for private test harnesses without a public surface.
    readme_mentions: &'static [&'static str],
}

fn crate_contracts() -> &'static [CrateContract] {
    &[
        CrateContract {
            name: "syl",
            rank: 9,
            dependencies: &[
                "syl_emit",
                "syl_query",
                "syl_session",
                "syl_span",
                "syl_syntax",
            ],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_session",
                "syl_query",
                "syl_emit",
                "syl_hir",
                "syl_sema",
                "syl_elab",
                "Public Surface Policy",
            ],
        },
        CrateContract {
            name: "syl_span",
            rank: 0,
            dependencies: &[],
            dev_dependencies: &[],
            readme_mentions: &["`std` only", "syl_syntax", "syl_sema", "syl_elab", "syl_hw"],
        },
        CrateContract {
            name: "syl_sv_names",
            rank: 0,
            dependencies: &[],
            dev_dependencies: &[],
            readme_mentions: &["`std` only", "SystemVerilog", "syl_elab", "syl_emit"],
        },
        CrateContract {
            name: "syl_syntax",
            rank: 1,
            dependencies: &["syl_span", "syl_sv_names"],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_span",
                "syl_hir",
                "syl_sema",
                "syl_elab",
                "error recovery",
            ],
        },
        CrateContract {
            name: "syl_hir",
            rank: 2,
            dependencies: &["syl_span", "syl_syntax"],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_span",
                "syl_syntax",
                "syl_sema",
                "syl_elab",
                "stable IDs",
            ],
        },
        CrateContract {
            name: "syl_sema",
            rank: 3,
            dependencies: &["syl_hir", "syl_span", "syl_syntax"],
            dev_dependencies: &["syl_elab", "syl_emit", "syl_hw"],
            readme_mentions: &[
                "syl_hir",
                "syl_syntax",
                "syl_span",
                "syl_elab",
                "syl_emit",
                "syl_hw",
                "semantic side tables",
                "semantic hover/definition/completion",
            ],
        },
        CrateContract {
            name: "syl_elab",
            rank: 4,
            dependencies: &["syl_hir", "syl_hw", "syl_sema", "syl_span", "syl_sv_names"],
            dev_dependencies: &["syl_syntax"],
            readme_mentions: &[
                "syl_hir",
                "syl_sema",
                "syl_hw",
                "syl_emit",
                "TirAnalysis",
                "HardwareCompiler",
                "ParametricHwDesign",
            ],
        },
        CrateContract {
            name: "syl_hw",
            rank: 3,
            dependencies: &["syl_span"],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_span",
                "syl_elab",
                "syl_emit",
                "backend-neutral",
                "data contract",
            ],
        },
        CrateContract {
            name: "syl_sim",
            rank: 5,
            dependencies: &["syl_elab", "syl_hw", "syl_span"],
            dev_dependencies: &["syl_emit", "syl_sema", "syl_syntax"],
            readme_mentions: &["SimDesign", "syl_elab", "syl_hw", "comb_eval_order"],
        },
        CrateContract {
            name: "syl_emit",
            rank: 5,
            dependencies: &["syl_hw", "syl_sv_names"],
            dev_dependencies: &[],
            readme_mentions: &["syl_hw", "syl_elab", "SystemVerilog", "backend entry point"],
        },
        CrateContract {
            name: "syl_session",
            rank: 6,
            dependencies: &["syl_elab", "syl_hw", "syl_sema", "syl_span", "syl_syntax"],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_elab",
                "syl_hw",
                "syl_sema",
                "syl_query",
                "AnalysisSnapshot",
                "semantic analysis",
                "workspace",
            ],
        },
        CrateContract {
            name: "syl_query",
            rank: 7,
            dependencies: &[
                "syl_hir",
                "syl_sema",
                "syl_session",
                "syl_span",
                "syl_syntax",
            ],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_hir",
                "syl_session",
                "syl_sema",
                "syl_syntax",
                "syl_elab",
                "syl_lsp",
                "protocol-neutral",
            ],
        },
        CrateContract {
            name: "syl_lsp",
            rank: 8,
            dependencies: &["syl_query", "syl_session", "syl_span"],
            dev_dependencies: &[],
            readme_mentions: &[
                "syl_query",
                "syl_session",
                "tower-lsp",
                "UTF-16",
                "syl_elab",
                "syl_emit",
            ],
        },
        CrateContract {
            name: "syl_csr",
            rank: 2,
            dependencies: &["syl_span", "syl_syntax"],
            dev_dependencies: &[],
            readme_mentions: &["syl_span", "syl_syntax", "SimpleBus", "schema_version"],
        },
        CrateContract {
            name: "syl_fuzz",
            rank: 4,
            dependencies: &["syl_sema", "syl_span", "syl_syntax"],
            dev_dependencies: &[],
            readme_mentions: &[],
        },
        CrateContract {
            name: "syl-linux-board",
            rank: 9,
            dependencies: &["syl_session", "syl_sim", "syl_span"],
            dev_dependencies: &[],
            readme_mentions: &[],
        },
        CrateContract {
            name: "sylc",
            rank: 9,
            dependencies: &[
                "syl_csr",
                "syl_emit",
                "syl_session",
                "syl_sim",
                "syl_span",
                "syl_sv_names",
                "syl_syntax",
            ],
            dev_dependencies: &["syl_elab", "syl_hw", "syl_query", "syl_sema"],
            readme_mentions: &[
                "syl_csr",
                "syl_session",
                "syl_emit",
                "syl_elab",
                "syl_hir",
                "syl_sema",
                "CLI",
            ],
        },
    ]
}

fn required_readme_headings() -> [&'static str; 8] {
    [
        "## Responsibilities",
        "## Inputs",
        "## Outputs",
        "## Allowed Dependencies",
        "## Forbidden Dependencies",
        "## Allowed Responsibilities",
        "## Forbidden Responsibilities",
        "## Public Surface Policy",
    ]
}

fn workspace_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(|path| path.parent())
        .expect("sylc crate should be nested under workspace/crates")
        .to_path_buf()
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

fn workspace_dependencies(names: &BTreeSet<String>) -> BTreeSet<String> {
    let packages = metadata::workspace();
    names
        .iter()
        .filter(|name| packages.contains_key(*name) || name.starts_with("syl_"))
        .cloned()
        .collect()
}

fn set_of(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

const FIXTURE_CONTRACTS: [&str; 7] = [
    "syl_span",
    "syl_hw",
    "syl_elab",
    "syl_emit",
    "syl_sim",
    "syl_syntax",
    "syl_hir",
];

fn fixture_workspace() -> metadata::Workspace {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        r#"
        [workspace]
        members = ["crates/*"]
        resolver = "2"
        [workspace.dependencies]
        inherited = { package = "syl_hw", path = "crates/syl_hw" }
    "#,
    )
    .unwrap();
    for name in ["frontend"].into_iter().chain(FIXTURE_CONTRACTS) {
        let dir = root.join("crates").join(name);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        let dependencies = if name == "frontend" {
            r#"
                publish = false
                [dependencies]
                syl_span = { path = "../syl_span" }
                inherited.workspace = true
                parser = { package = "syl_syntax", path = "../syl_syntax", optional = true }
                [target.'cfg(target_os = "none")'.dependencies]
                lowering = { package = "syl_hir", path = "../syl_hir" }
                [target.'cfg(target_os = "none")'.dependencies.special]
                package = "syl_elab"
                path = "../syl_elab"
                optional = true
                [dev-dependencies]
                printer = { package = "syl_emit", path = "../syl_emit" }
                [build-dependencies]
                syl_sim = { path = "../syl_sim" }
            "#
        } else {
            ""
        };
        fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2024'\n{dependencies}"
            ),
        )
        .unwrap();
    }
    metadata::read(root)
}

#[test]
#[should_panic(expected = r#"workspace members missing dependency contracts: {"frontend"}"#)]
fn architecture_rejects_an_unregistered_private_workspace_member() {
    let packages = fixture_workspace();
    assert_contract_coverage(&packages, FIXTURE_CONTRACTS);
}

#[test]
fn architecture_dependencies_use_package_names_on_every_target() {
    let packages = fixture_workspace();
    let edges = &packages["frontend"];
    assert!(edges.private);
    assert!(!packages["syl_span"].private);
    assert_eq!(
        edges.normal,
        set_of(&["syl_span", "syl_hw", "syl_elab", "syl_syntax", "syl_hir"])
    );
    assert_eq!(edges.required, set_of(&["syl_span", "syl_hw"]));
    assert_eq!(edges.dev, set_of(&["syl_emit"]));
    assert_eq!(edges.build, set_of(&["syl_sim"]));
}

fn dependency_cycles(graph: &BTreeMap<&'static str, BTreeSet<String>>) -> Vec<String> {
    let mut state = BTreeMap::new();
    let mut stack = Vec::new();
    let mut cycles = BTreeSet::new();

    for crate_name in graph.keys().copied() {
        visit_for_cycles(crate_name, graph, &mut state, &mut stack, &mut cycles);
    }

    cycles.into_iter().collect()
}

fn visit_for_cycles(
    crate_name: &'static str,
    graph: &BTreeMap<&'static str, BTreeSet<String>>,
    state: &mut BTreeMap<&'static str, VisitState>,
    stack: &mut Vec<&'static str>,
    cycles: &mut BTreeSet<String>,
) {
    match state.get(crate_name) {
        Some(VisitState::Visiting) => {
            if let Some(start) = stack.iter().position(|entry| *entry == crate_name) {
                let mut cycle: Vec<_> = stack[start..]
                    .iter()
                    .map(|entry| (*entry).to_string())
                    .collect();
                cycle.push(crate_name.to_string());
                cycles.insert(cycle.join(" -> "));
            }
            return;
        }
        Some(VisitState::Visited) => return,
        None => {}
    }

    state.insert(crate_name, VisitState::Visiting);
    stack.push(crate_name);

    if let Some(dependencies) = graph.get(crate_name) {
        for dependency in dependencies {
            let Some(next) = graph
                .keys()
                .copied()
                .find(|candidate| *candidate == dependency)
            else {
                continue;
            };
            visit_for_cycles(next, graph, state, stack, cycles);
        }
    }

    stack.pop();
    state.insert(crate_name, VisitState::Visited);
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum VisitState {
    Visiting,
    Visited,
}
