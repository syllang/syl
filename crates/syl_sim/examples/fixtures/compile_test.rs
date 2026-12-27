//! Shared in-memory source loader for simulator tests and benchmarks.
//! Use the same per-module elaboration as sylc so driver checks see the
//! real port directions, including generated Reset<D> outputs.
use syl_elab::{ElaborationOutput, HardwareCompiler};
use syl_sema::{SemanticSession, SemanticSourceFile};
use syl_span::SourceId;
use syl_syntax::{Item, SourceParser};

pub fn compile(files: &[(&str, &str)]) -> ElaborationOutput {
    let output = elaborate(files);
    assert!(output.hwir().is_some(), "{:?}", output.diagnostics());
    output
}

pub fn elaborate(files: &[(&str, &str)]) -> ElaborationOutput {
    let ast: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(i, (_, source))| {
            SourceParser::new_in(source, SourceId::new(i))
                .parse_file()
                .expect("fixture parses")
        })
        .collect();
    let sources: Vec<_> = files
        .iter()
        .zip(&ast)
        .map(|((path, _), ast)| {
            SemanticSourceFile::new(path.split('.').map(str::to_owned).collect(), ast)
        })
        .collect();
    let mut paths = Vec::new();
    for source in &sources {
        for item in &source.ast().items {
            let name = match item {
                Item::Cell(cell) => &cell.name,
                Item::ExternCell(cell) => &cell.name,
                _ => continue,
            };
            let mut path = source.module_path().to_vec();
            path.push(name.clone());
            paths.push(path);
        }
    }
    let hir = SemanticSession::new_sources(sources).resolve_hir().unwrap();
    let tir = hir.check_tir().unwrap();
    let compiler = HardwareCompiler::new();
    let const_mir = compiler.const_mir_stage(&tir).unwrap();
    let map_ir = compiler.map_ir_stage(&tir).unwrap();
    let modules: Vec<_> = paths
        .iter()
        .map(|path| {
            compiler
                .module_eir_stage(&tir, &const_mir, &map_ir, path)
                .unwrap()
        })
        .collect();
    compiler.output_from_modules(&modules.iter().collect::<Vec<_>>(), &|| false)
}
