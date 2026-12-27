//! Compile one reachable design. All artifacts are preflighted together before publishing.
mod binding;
mod interface;
mod report;
mod resources;
mod synthesis;
mod tool;

use crate::{
    cli_error,
    output::{write_outputs, write_stdout},
    project_error_io,
};
use clap::Args;
use interface::{Interface, Parameter, Port, Role};
use report::BuildReport;
pub(crate) use report::{ReportOptions, report};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use syl_emit::SystemVerilogBackend;
use syl_session::AnalysisSnapshot;
use syl_span::Diagnostic;
pub(crate) use synthesis::{SynthOptions, synthesize};

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct BuildOptions {
    /// Select an emitted module name or dotted Syl path.
    #[arg(long, value_name = "NAME")]
    top: String,
    /// Write the selected RTL, filelist.f, interface.md and report.json here.
    #[arg(long, default_value = "build", value_name = "DIR")]
    out_dir: PathBuf,
    /// Link a checked import-sv binding. Repeat for each reachable external cell.
    #[arg(long = "binding", value_name = "PATH")]
    bindings: Vec<PathBuf>,
    /// Print the report as a versioned JSON document.
    #[arg(long)]
    json: bool,
}

pub(crate) fn run<'a>(
    snapshot: &AnalysisSnapshot,
    options: &BuildOptions,
    protected: impl Iterator<Item = &'a Path>,
) -> Result<()> {
    let bundle = Bundle::emit(snapshot, options)?;
    bundle.publish(options, protected)
}

fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_BUILD", message)
}

// Only these backend names can be used as standalone file stems or tool identifiers.
fn identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
}

struct Bundle {
    report: BuildReport,
    files: Vec<(String, String)>,
    protected: Vec<PathBuf>,
}

impl Bundle {
    fn emit(snapshot: &AnalysisSnapshot, options: &BuildOptions) -> Result<Self> {
        let hwir = snapshot
            .hwir()
            .ok_or_else(|| error("missing hardware graph"))?;
        let selection = hwir
            .select_top(&options.top)
            .map_err(|e| error(e.to_string()))?;
        let top = selection.top();
        let imports = binding::Imports::resolve(
            snapshot,
            &options.bindings,
            selection
                .modules()
                .iter()
                .filter(|m| m.is_extern())
                .map(|m| (m.name(), m.origin().map(|origin| origin.source()))),
        )?;
        let sv = SystemVerilogBackend::new()
            .emit_top_files_with_options(hwir, &options.top, &Default::default(), None)
            .map_err(|e| cli_error("E_EMIT", e.to_string()))?;
        let parameters = top
            .params()
            .iter()
            .map(|param| Parameter {
                name: param.name().into(),
                is_bool: param.is_bool(),
                default_expr: param.default_expr().map(|_| param.default().into()),
                documentation: param.doc().map(str::to_owned),
            })
            .collect();
        let ports = top
            .ports()
            .iter()
            .map(|port| {
                let domain = port.domain();
                Ok(Port {
                    name: port.name().into(),
                    source_name: port.source_name().into(),
                    direction: port.direction().try_into()?,
                    width_expr: port.width().into(),
                    role: Role::from_domain(domain.is_clock(), domain.reset())?,
                    domain: domain.name().map(str::to_owned),
                    documentation: port.doc().map(str::to_owned),
                })
            })
            .collect::<Result<_>>()?;
        let mut files = imports.files;
        files.extend(
            sv.files()
                .iter()
                .map(|file| (file.file_name().to_owned(), file.content().to_owned())),
        );
        let report = BuildReport {
            schema_version: 1,
            synthesis: None,
            top: top.name().into(),
            modules: sv
                .files()
                .iter()
                .map(|file| file.module_name().into())
                .collect(),
            bindings: imports.bindings,
            filelist: files.iter().map(|(name, _)| name.clone()).collect(),
            interface: Interface {
                canonical_path: top.canonical_path().to_vec(),
                documentation: top.doc().map(str::to_owned),
                parameters,
                ports,
            },
        };
        report.validate()?;
        files.push(("filelist.f".into(), report.filelist.join("\n") + "\n"));
        files.push((
            "interface.md".into(),
            report.interface.markdown(&report.top),
        ));
        Ok(Self {
            report,
            files,
            protected: imports.protected,
        })
    }

    fn publish<'a>(
        mut self,
        options: &BuildOptions,
        protected: impl Iterator<Item = &'a Path>,
    ) -> Result<()> {
        self.report.validate()?;
        self.files
            .push(("report.json".into(), self.report.render(true)?));
        let dir = &options.out_dir;
        fs::create_dir_all(dir)
            .map_err(|e| cli_error("E_IO", format!("cannot create {}: {e}", dir.display())))?;
        let mut outputs = Vec::with_capacity(self.files.len());
        for (name, text) in &self.files {
            let path = dir.join(name);
            match fs::symlink_metadata(&path) {
                Ok(meta) if !meta.is_file() => {
                    return Err(error(format!(
                        "refusing non-regular output {}",
                        path.display()
                    )));
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(project_error_io(e)),
                _ => {}
            }
            outputs.push((path, text.as_str()));
        }
        let mut inputs = protected.collect::<Vec<_>>();
        inputs.extend(self.protected.iter().map(PathBuf::as_path));
        write_outputs(outputs, inputs.into_iter())?;
        write_stdout(&self.report.render(options.json)?)
    }
}
