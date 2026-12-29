# Syl for Visual Studio Code

Open a `.syl` file to activate the language client. Syntax highlighting, comment
toggling and bracket pairs are built in. For completion, navigation, diagnostics,
rename and Format Document, install the matching server with
`cargo install --path crates/syl_lsp` from the Syl repository. The client runs
`syl_lsp` on PATH. To use a local build, set `syl.lsp.path` to the absolute path
of the executable in user settings and reload the window.

## Development

Build the server with `cargo build -p syl_lsp` in the repository. In this
directory run `npm ci` and `npm test`. The tests load the grammar with TextMate
and Oniguruma and connect to the debug server over stdio. Set `SYL_LSP` to test
another binary. Run `code --extensionDevelopmentPath="$PWD"` to try it in VS Code.

To exercise hardware navigation and source maps in the extension host, put the
matching `syl_lsp` on PATH and run
`code --extensionDevelopmentPath="$PWD" --extensionTestsPath="$PWD/tests/extension-host.test.js"`.
