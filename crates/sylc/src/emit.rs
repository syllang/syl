//! SystemVerilog emission from an already checked snapshot.

use crate::{
    cli::OutputArgs,
    cli_error,
    output::{write_outputs, write_stdout},
    project::{Analysis, missing_graph},
    project_error_io,
    source_map::{Artifact, SourceLookup},
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use syl_emit::EmitOptions;
use syl_span::Diagnostic;

pub(crate) fn run(analysis: &Analysis, output: OutputArgs) -> Result<(), Box<Diagnostic>> {
    let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
    let target = crate::rtl::Target::select(analysis, output.top.as_deref(), &output.params)?;
    let top = target.top.as_deref();
    let backend = target.backend();
    let options = EmitOptions::new().with_source_comments(output.source_comments);
    let lookup = SourceLookup(analysis.snapshot.source_map());
    if let Some(dir) = output.out_dir {
        let bundle = match top {
            Some(top) => backend.emit_top_files_with_options(hwir, top, &options, Some(&lookup)),
            None => backend.emit_files_with_options(hwir, &options, Some(&lookup)),
        }
        .map_err(emit_error)?;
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
                append_filelist_path(&mut filelist, &directory.join(file.file_name()))?;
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
        let map;
        if let Some(path) = output.source_map {
            map = Artifact::Split(&bundle).json(
                analysis.snapshot.source_map(),
                Some(&directory),
                &target,
                output.source_comments,
            )?;
            outputs.push((path, &map));
        }
        return write_outputs(outputs, analysis.protected());
    }
    if let Some(path) = output.source_map {
        let mapped = backend
            .emit_mapped_with_options(hwir, top, &options, Some(&lookup))
            .map_err(emit_error)?;
        let map = Artifact::Combined(&mapped).json(
            analysis.snapshot.source_map(),
            output.out_path.as_deref(),
            &target,
            output.source_comments,
        )?;
        return write_source(
            analysis,
            output.out_path,
            mapped.content(),
            Some((path, &map)),
        );
    }
    let verilog = match top {
        Some(top) => backend.emit_top_with_options(hwir, top, &options, Some(&lookup)),
        None => backend.emit_with_options(hwir, &options, Some(&lookup)),
    }
    .map_err(emit_error)?;
    write_source(analysis, output.out_path, &verilog, None)
}

fn write_source(
    analysis: &Analysis,
    output: Option<PathBuf>,
    verilog: &str,
    map: Option<(PathBuf, &str)>,
) -> Result<(), Box<Diagnostic>> {
    if let Some(path) = output {
        let mut files = vec![(path, verilog)];
        files.extend(map);
        write_outputs(files, analysis.protected())
    } else {
        if let Some(map) = map {
            write_outputs(vec![map], analysis.protected())?;
        }
        write_stdout(verilog)
    }
}

/// External command files contain absolute paths. A lossy path, line break,
/// quote or environment substitution can silently select a different source.
fn append_filelist_path(list: &mut String, path: &Path) -> Result<(), Box<Diagnostic>> {
    let unrepresentable = || {
        cli_error(
            "E_CLI",
            format!(
                "use a filelist inside --out-dir because an external filelist cannot represent {path:?}"
            ),
        )
    };
    let entry = path.to_str().ok_or_else(unrepresentable)?;
    let expands_variable = entry.split('$').skip(1).any(|suffix| {
        suffix.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '{' | '('))
    });
    if entry.contains(['"', '\n', '\r']) || expands_variable {
        return Err(unrepresentable());
    }
    let quote = entry.contains(char::is_whitespace);
    if quote {
        list.push('"');
    }
    for ch in entry.chars() {
        // A component beginning with '*' would start a block comment even
        // inside quotes in a Verilator command file.
        if matches!(ch, '\\' | '*') {
            list.push('\\');
        }
        list.push(ch);
    }
    if quote {
        list.push('"');
    }
    list.push('\n');
    Ok(())
}

fn emit_error(error: syl_emit::CompileError) -> Box<Diagnostic> {
    let code = match error {
        syl_emit::CompileError::Top(_) => "E_EMIT_TOP",
        _ => "E_EMIT",
    };
    cli_error(code, error.to_string())
}
