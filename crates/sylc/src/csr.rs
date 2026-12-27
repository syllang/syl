use crate::{Report, cli_error, output::write_outputs};
use clap::Args;
use std::{
    fs,
    path::{Path, PathBuf},
};
use syl_csr::RegisterMap;
use syl_session::DocumentUri;
use syl_span::Diagnostic;

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct CsrArgs {
    /// Version 1 register map in TOML.
    #[arg(value_name = "MAP.toml")]
    pub map: PathBuf,
    /// Validate the map without writing files.
    #[arg(long)]
    check: bool,
    /// Generate NAME.syl, NAME.h, NAME.rs and NAME.md in DIR.
    #[arg(
        long,
        value_name = "DIR",
        required_unless_present = "check",
        conflicts_with = "check"
    )]
    out_dir: Option<PathBuf>,
}

pub(crate) fn run<'a>(
    args: &CsrArgs,
    report: &mut Report,
    protected: impl Iterator<Item = &'a Path>,
) -> Result<(), Box<Diagnostic>> {
    let text = fs::read_to_string(&args.map).map_err(|e| {
        cli_error(
            "E_IO",
            format!("failed to read {}: {e}", args.map.display()),
        )
    })?;
    let uri = DocumentUri::from_file_path(&args.map);
    let source = report.source_map.add_file(uri.into_string(), text);
    let file = report
        .source_map
        .file(source)
        .expect("registered map source");
    let map = match RegisterMap::parse_toml(file) {
        Ok(map) => map,
        Err(errors) => {
            report.diagnostics.extend(errors);
            return Ok(());
        }
    };
    let Some(dir) = &args.out_dir else {
        return Ok(());
    };
    fs::create_dir_all(dir)
        .map_err(|e| cli_error("E_IO", format!("failed to create {}: {e}", dir.display())))?;
    let artifacts = [
        ("syl", map.syl()),
        ("h", map.c_header()),
        ("rs", map.rust()),
        ("md", map.markdown()),
    ];
    let outputs = artifacts
        .iter()
        .map(|(extension, text)| {
            (
                dir.join(format!("{}.{extension}", map.name())),
                text.as_str(),
            )
        })
        .collect();
    write_outputs(outputs, protected)
}
