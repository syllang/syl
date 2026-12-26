#[tokio::main]
async fn main() {
    let no_std = std::env::args_os().skip(1).any(|arg| arg == "--no-std");
    syl_lsp::SylLspServerRunner::new()
        .with_no_std(no_std)
        .serve()
        .await;
}
