# Contributing to Syl

Thank you for your interest in contributing to Syl! We welcome bug reports, feature proposals, architectural discussions, and pull requests through GitHub.

## Reporting issues & proposing designs

Open a GitHub issue to report defects, request tooling or language improvements, or discuss design tradeoffs before starting a large change.

- **Bug reports** are easiest to act on when they include the observed behavior, expected behavior, a minimal standalone `.syl` reproduction (or CLI command sequence), compiler/OS details, and full diagnostic or backtrace output.
- **Design proposals** should state the hardware or developer workflow problem clearly, list concrete language or backend constraints, and weigh the tradeoffs of the proposed approach against simpler alternatives.

## Pull requests & code review

Keep pull requests focused on a single coherent change and leave unrelated refactoring or formatting sweeps out of the diff. In your pull request description:

1. Explain *what* changed and *why*.
2. Summarize how you validated the change (unit/integration tests, conformance fixtures, simulation runs, or quality gates).
3. Highlight any user-visible CLI, diagnostic, SystemVerilog emission, or public Rust API changes.
4. Exclude generated build or simulation outputs unless they are intentionally tracked snapshots.

Break multi-step work into small, self-contained commits where each step builds cleanly and tells a clear part of the story. Code review prioritizes soundness, diagnostic clarity, architectural boundaries, and long-term maintainability—keep feedback technical, specific, and constructive.

## Commit message & scope policy

Every commit header must use [Conventional Commits](https://www.conventionalcommits.org/) with an explicit responsibility scope validated against [`.commit-scope.json`](.commit-scope.json):

```text
type(scope): subject
type(scope)!: subject
```

Scope selection enforces accurate blame and clean release notes across the 17-crate workspace:

- **Choose the narrowest valid scope** covering all paths modified in the commit:
  - A single atomic crate or directory scope (such as `syl_syntax`, `syl_sim`, `cpu-lab`, `docs`, `project`, or `workspace-config`).
  - An explicit `+` combination of up to **three** scopes (such as `syl_query+syl_lsp` or `docs+project`).
  - A configured composite domain scope (`frontend`, `backend`, `ide`, `cli`, `quality`, `toolchain`, or `language`) when more than three atomic scopes within that domain change together.
- **Never widen a scope unnecessarily**: If `syl_syntax` alone covers the diff, use `syl_syntax` rather than `frontend`. If no valid scope covers a mixed diff cleanly, split the work into separate commits.
- **Broad escape-hatch scopes are rejected**: `.`, `workspace`, `repo`, `all`, `misc`, `multi`, and `cross` are forbidden.
- **Breaking changes (`type(scope)!: subject`)**: May include supporting updates outside the declared scope, provided the scope covers at least one changed path and remains the narrowest accurate name for the primary breaking boundary.
- **Squash merges**: Pull request titles are linted as Conventional Commit headers with a valid scope name, while per-commit path coverage remains enforced on the individual commits inside multi-step branches.

Examples:

- `feat(syl_syntax): tighten parser recovery around match arms`
- `fix(syl_query+syl_lsp): suppress invalid assignment completions`
- `chore(toolchain): enforce commit scope policy in CI`
- `chore(workspace-config): add repository scope policy`

## Test organization

Syl strictly separates implementation files from test modules (per `AGENTS.md`):

- **Zero inline Rust tests**: Never place inline `#[cfg(test)] mod tests { ... }` blocks inside production source files.
- **Unit tests**: Place unit tests in a dedicated sibling submodule file—for example, `foo/tests.rs` alongside `foo/mod.rs` (or `foo/bar_test.rs`).
- **Integration tests**: Place crate and workspace integration suites under dedicated `tests/` directories (such as `crates/sylc/tests/` or top-level `tests/`), and add language/backend regression fixtures under [`conformance/`](conformance/README.md).
- **Test file naming**: Every test filename must contain the substring `test` (for example, `tests.rs`, `conformance_test.rs`, or `test_public_api.py`).

## Toolchain & architectural standards

- **Rust version & edition**: All workspace crates use **Rust 2024 edition** with a Minimum Supported Rust Version (MSRV) of **Rust 1.88** (`workspace.package.rust-version`). `rust-toolchain.toml` and CI track stable Rust at or above that floor.
- **Complete default builds**: Default `cargo build` and `cargo test` invocations build the complete parser, semantic analyzer, elaborator, SystemVerilog emitter, simulator, session/query layers, LSP server, CLI, and quality harnesses. Any new optional Cargo feature must document its consumer, default state, and SemVer impact before merging.
- **Crate metadata & boundaries**: Publishable crates carry `description`, `license`, `readme`, `repository`/`homepage`, and workspace MSRV metadata. Respect the one-way dependency DAG enforced by `crates/sylc/tests/architecture_contracts_test.rs`: expose explicit public exports, avoid broad wildcard re-exports, keep diagnostics structured with stable codes, keep source files concise, and never commit unresolved debt markers.
- **Documentation snippets**: Every fenced ```` ```syl ```` block across all Markdown files in the repository is parsed during CI by `scripts/check_docs_syl.py`. Use ```` ```syl ```` only for complete, valid Syl declarations, and use ```` ```text ```` when illustrating invalid syntax or partial pseudocode.

## Running the quality gates

Before opening a pull request for release work, cross-crate refactors, or public API changes, run the repository quality gate from the workspace root:

```sh
./scripts/quality_gate.sh
```

`quality_gate.sh` mirrors CI in a single pass: Python harness tests, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --all-targets --no-fail-fast`, parser fuzz smoke, example compilation and Verilator simulation checks, Markdown Syl snippet parsing, public API surface checks (`scripts/check_public_api.py --check`), rustdoc builds, whitespace diff checks, and debt-marker/artifact scans.

When modifying synthesis, formal verification, equivalence, or FPGA board flows, run the hardware gate as well (see `python3 scripts/hardware_gate.py --help` to target specific EDA tool groups).

## License

By contributing to Syl, you agree that your contributions are licensed under the Apache License, Version 2.0 ([LICENSE](LICENSE)).
