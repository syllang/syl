use crate::{Report, cli_error, output::write_outputs};
use clap::{ArgGroup, Args};
use std::{
    fs,
    path::{Path, PathBuf},
};
use syl_csr::RegisterMap;
use syl_session::DocumentUri;
use syl_span::Diagnostic;

const EXAMPLE: &str = r#"Start the cell name with A–Z. Use 1–32 address bits and 8, 16, 32 or 64
data bits. Offsets count bytes and must align to a full data word.
Stored rw and w1c fields require reset. Live ro inputs and one-cycle
pulse outputs omit reset. Integers are unsigned by default. Set
signed = true for two's complement integers and Syl, C and Rust
encode/decode helpers. A quoted hex reset such as "0xffffffffffffffff"
specifies the raw bits for either interpretation.

Example map

schema_version = 1
name = "LedCsr"
address_width = 8
data_width = 32

[[registers]]
name = "control"
offset = 0
fields = [
    { name = "enable", lsb = 0, width = 1, access = "rw", reset = 0 },
    { name = "bias", lsb = 8, width = 8, access = "rw", signed = true, reset = -1 },
]"#;

#[derive(Debug, PartialEq, Eq, Args)]
#[command(
    group(ArgGroup::new("operation").args(["check", "out_dir"]).required(true)),
    after_help = EXAMPLE,
)]
pub(crate) struct CsrArgs {
    /// Version 1 register map in TOML.
    #[arg(value_name = "MAP.toml")]
    pub map: PathBuf,
    /// Validate the map without writing files.
    #[arg(long)]
    check: bool,
    /// Generate NAME.syl, NAME.h, NAME.rs and NAME.md in DIR.
    #[arg(long, value_name = "DIR")]
    out_dir: Option<PathBuf>,
    /// Also generate NAMEWiring.syl with typed input and output bundles.
    /// Compile it with --package-root DIR.
    #[arg(long, requires = "out_dir", conflicts_with = "check")]
    wiring: bool,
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
    let wiring = args.wiring.then(|| map.wiring());
    let outputs = artifacts
        .iter()
        .map(|(extension, text)| {
            (
                dir.join(format!("{}.{extension}", map.name())),
                text.as_str(),
            )
        })
        .chain(
            wiring
                .as_deref()
                .map(|text| (dir.join(format!("{}Wiring.syl", map.name())), text)),
        )
        .collect();
    write_outputs(outputs, protected)
}
