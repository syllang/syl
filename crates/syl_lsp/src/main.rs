#[tokio::main]
async fn main() {
    let mut no_std = false;
    for arg in std::env::args_os().skip(1) {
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
