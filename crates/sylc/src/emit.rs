//! SystemVerilog emission from an already checked snapshot.

use crate::{
    cli::OutputArgs,
    cli_error,
    output::{write_outputs, write_stdout},
    project::{Analysis, missing_graph},
    project_error_io,
};
use std::{fs, path::Path};
use syl_emit::{EmitOptions, SourceLocation, SourceLocationLookup, SystemVerilogBackend};
use syl_span::{Diagnostic, SourceMap, Span};

pub(crate) fn run(analysis: &Analysis, output: OutputArgs) -> Result<(), Box<Diagnostic>> {
    let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
    let backend = SystemVerilogBackend::new();
    let options = EmitOptions::new().with_source_comments(output.source_comments);
    let lookup = SourceLookup(analysis.snapshot.source_map());
    if let Some(dir) = output.out_dir {
        let bundle = backend
            .emit_files_with_options(hwir, &options, Some(&lookup))
            .map_err(|err| cli_error("E_EMIT", err.to_string()))?;
        let list = output.filelist.unwrap_or_else(|| dir.join("filelist.f"));
        fs::create_dir_all(&dir).map_err(|err| {
            cli_error("E_IO", format!("failed to create {}: {err}", dir.display()))
        })?;
        let directory = fs::canonicalize(&dir).map_err(project_error_io)?;
        let list_parent = list
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let list_dir = fs::canonicalize(list_parent).map_err(project_error_io)?;
        let mut outputs = Vec::new();
        let mut filelist = String::new();
        for file in bundle.files() {
            outputs.push((dir.join(file.file_name()), file.content()));
            if list_dir != directory {
                let path = directory.join(file.file_name());
                let entry = path.to_string_lossy();
                if entry.contains(char::is_whitespace) {
                    filelist.push('"');
                    filelist.push_str(&entry);
                    filelist.push('"');
                } else {
                    filelist.push_str(&entry);
                }
                filelist.push('\n');
            }
        }
        outputs.push((
            list,
            if list_dir == directory {
                bundle.filelist()
            } else {
                &filelist
            },
        ));
        return write_outputs(outputs, analysis.protected());
    }
    let verilog = backend
        .emit_with_options(hwir, &options, Some(&lookup))
        .map_err(|err| cli_error("E_EMIT", err.to_string()))?;
    if let Some(path) = output.out_path {
        write_outputs(vec![(path, &verilog)], analysis.protected())
    } else {
        write_stdout(&verilog)
    }
}

struct SourceLookup<'a>(&'a SourceMap);
impl SourceLocationLookup for SourceLookup<'_> {
    fn lookup(&self, index: usize, offset: usize) -> Option<SourceLocation> {
        let id = syl_span::SourceId::new(index);
        let file = self.0.file(id)?;
        let position = file.utf16_range(Span::new_in(id, offset, offset))?.start;
        Some(SourceLocation::new(file.uri(), position.line + 1))
    }
}
