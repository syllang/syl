//! Import concrete SystemVerilog interfaces as linkable Syl extern cells.
mod abi;
mod binding;
mod boundary;
mod frontend;
mod json;
mod options;
mod render;
mod xml;

pub(crate) use binding::read_binding;
pub(crate) use options::Options;

use crate::{cli_error, output::write_outputs, project_error_io};
use std::{
    fs,
    path::{Path, PathBuf},
};
use syl_span::Diagnostic;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

fn invalid(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_IMPORT_SV", message)
}

pub(crate) fn run<'a>(
    options: &Options,
    inputs: &'a [PathBuf],
    protected: impl Iterator<Item = &'a Path>,
) -> Result<()> {
    let request = options.request()?;
    let frontend = frontend::Frontend::new(binding::source_files(inputs)?)?;
    let abi = frontend.elaborate(&request)?;
    let declaration = render::declaration(&abi);
    let adapter = render::adapter(&abi);
    frontend.validate(&abi, &declaration, &adapter)?;

    if !options.check {
        fs::create_dir_all(&options.out_dir).map_err(project_error_io)?;
    }
    let dir = options.out_dir.canonicalize().map_err(project_error_io)?;
    let syl = dir.join(format!("{}.syl", abi.cell));
    let sv = dir.join(format!("{}.sv", abi.cell));
    let path = dir.join(format!("{}.json", abi.cell));
    let manifest = binding::Manifest::generate(&dir, abi, &frontend, &declaration, &adapter)?;
    let json = manifest.json()?;
    if options.check {
        let binding = read_binding(&path)?;
        let expected = frontend.sources().iter().map(PathBuf::as_path).chain([
            sv.as_path(),
            syl.as_path(),
            path.as_path(),
        ]);
        if binding.cell != request.cell
            || binding.declaration_text() != declaration
            || binding.source_text(frontend.sources().len())? != adapter
            || binding.protected().ne(expected)
            || fs::read_to_string(&path).map_err(project_error_io)? != json
        {
            return Err(invalid(format!("stale SV binding {}", path.display())));
        }
        return Ok(());
    }

    manifest.check_existing(&dir, &path)?;
    write_outputs(
        vec![(syl, &declaration), (sv, &adapter), (path, &json)],
        protected.chain(inputs.iter().map(PathBuf::as_path)),
    )
}
