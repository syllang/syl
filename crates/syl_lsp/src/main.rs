const HELP: &str = "\
Syl language server

Usage: syl_lsp [--stdio] [--no-std]

Options:
      --stdio    Read LSP messages from stdin and write responses to stdout (default)
      --no-std   Disable implicit standard library discovery
  -h, --help     Print help
  -V, --version  Print version";

#[tokio::main]
async fn main() {
    let mut no_std = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--help" || arg == "-h" {
            println!("{HELP}");
            return;
        }
        if arg == "--version" || arg == "-V" {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            return;
        }
        no_std |= arg == "--no-std";
    }
    syl_lsp::SylLspServerRunner::new()
        .with_no_std(no_std)
        .serve()
        .await;
}
