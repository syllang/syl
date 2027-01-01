# Syl for Visual Studio Code

The official Syl extension pairs built-in TextMate syntax highlighting, bracket matching, and comment toggling with the incremental [`syl_lsp`](../../crates/syl_lsp) language server for real-time hardware design analysis, RTL source-map navigation, and simulation-verified quick fixes.

## Setup

Opening any `.syl` file activates the extension automatically. To enable semantic diagnostics, completions, go-to-definition, symbol rename, document formatting, and hardware design views, install the matching `syl_lsp` binary from your Syl checkout so it is available on `PATH`:

```sh
cargo install --path crates/syl_lsp
```

To point VS Code at a local debug or release build instead of `PATH`, set `"syl.lsp.path"` in your user settings to the absolute path of the `syl_lsp` executable and reload the VS Code window.

## Hardware inspection & RTL navigation

Beyond standard Language Server Protocol editing features, the extension provides a dedicated **Syl Hardware** explorer panel and editor context menu (**Syl Hardware**):

- **Signal & path analysis**: Run **Syl: Go to Driver**, **Syl: Find Consumers**, **Syl: Inspect Signal**, or **Syl: Explore Signal Paths and Latency** on any port, wire, or register under the cursor to trace combinational and sequential fan-in/fan-out cones.
- **Hierarchy & clock domains**: Run **Syl: Show Instance Hierarchy**, **Syl: Show Clock Domains**, or **Syl: Show Clock Domain Crossings** to audit elaborated module trees and CDC boundaries.
- **Source maps & VCD trace reports**: Open a JSON source map or `sylc trace` report via **Syl: Open RTL Map or Trace Report…**, jump bidirectionally between `.syl` declarations and generated `.sv` constructs with **Syl: Switch Between Syl and Generated RTL**, and scrub recorded signal values at specific simulation timestamps with **Syl: Sample Trace at Tick…**.
- **Verified quick fixes**: In a trusted local workspace, quick fixes for hardware diagnostics (such as duplicate driver removal) can preview a diff and run `sylc` recheck, test-plan simulation, and replay verification on an isolated copy before applying the edit to your buffer.

## Extension settings

| Setting | Default | Description |
| --- | --- | --- |
| `syl.lsp.path` | `"syl_lsp"` | Executable name or absolute path to `syl_lsp` (reload window after changing) |
| `syl.hardware.top` | `""` | Default top `cell` for hardware queries; prompts when empty and multiple cells exist |
| `syl.hardware.parameters` | `{}` | Parameter overrides for the top cell (decimal strings for `nat`, booleans for `bool`) |
| `syl.hardware.maxDepth` | `32` | Maximum traversal depth (`1..=256`) for hardware dependency paths |
| `syl.hardware.maxPaths` | `64` | Maximum number of paths (`1..=1024`) returned in a signal inspection |

## Local development & testing

From the repository root, build the debug language server first, then install dependencies and run the Node test suite inside `editors/vscode`:

```sh
cargo build -p syl_lsp
cd editors/vscode
npm ci
npm test
```

`npm test` validates the TextMate grammar with Oniguruma and exercises LSP editing, hardware tree queries, report rendering, pagination, and verified-edit guards against `target/debug/syl_lsp` over `stdio` (override the server binary path with the `SYL_LSP` environment variable).

To launch an interactive Extension Development Host window:

```sh
code --extensionDevelopmentPath="$PWD"
```

To run the end-to-end VS Code extension-host integration suite (covering live hardware navigation and `.syl` ↔ `.sv` source-map switching), ensure the matching `syl_lsp` binary is on `PATH` and run:

```sh
code --extensionDevelopmentPath="$PWD" --extensionTestsPath="$PWD/tests/extension-host.test.js"
```
