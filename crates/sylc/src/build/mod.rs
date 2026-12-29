//! Compile one reachable design. All artifacts are preflighted together before publishing.
mod binding;
mod board;
mod image;
mod interface;
mod report;
mod resources;
mod route;
mod synthesis;
mod tool;

use crate::{
    cli_error,
    output::{write_outputs, write_stdout},
    project::Analysis,
    project_error_io,
    rtl::Target,
    source_map::{Artifact, SourceLookup},
};
use clap::Args;
use interface::{Interface, Parameter, Port, Role};
use report::BuildReport;
pub(crate) use report::{ReportOptions, report};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use syl_emit::{EmitOptions, EmittedSvBundle};
use syl_session::{
    AnalysisSnapshot,
    instance::{InstanceMode, ResourceSource},
};
use syl_span::{Diagnostic, Span};
pub(crate) use synthesis::{SynthOptions, synthesize};

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

#[derive(Debug, PartialEq, Eq, Args)]
#[command(group(clap::ArgGroup::new("selected").args(["top", "instance"]).required(true)))]
pub(crate) struct BuildOptions {
    /// Select an emitted module name or dotted Syl path.
    #[arg(long, value_name = "NAME")]
    top: Option<String>,
    /// Fix a nat or bool parameter on --top. Repeat for multiple parameters.
    #[arg(long = "param", value_name = "NAME=VALUE", conflicts_with = "instance")]
    params: Vec<String>,
    /// Write the selected RTL, filelist.f, interface.md and report.json here.
    #[arg(long, default_value = "build", value_name = "DIR")]
    out_dir: PathBuf,
    /// Map generated SystemVerilog identifiers to Syl source locations.
    #[arg(long, value_name = "PATH")]
    source_map: Option<PathBuf>,
    /// Include Syl source locations in the SystemVerilog.
    #[arg(long)]
    source_comments: bool,
    /// Link a checked import-sv binding. Repeat for each reachable external cell.
    #[arg(long = "binding", value_name = "PATH")]
    bindings: Vec<PathBuf>,
    /// Validate a board.toml or its directory and emit board.pcf and board.sdc.
    #[arg(long, value_name = "PATH")]
    board: Option<PathBuf>,
    /// Print the report as a versioned JSON document.
    #[arg(long)]
    json: bool,
}

impl BuildOptions {
    fn target(&self, analysis: &Analysis) -> Result<Target> {
        Target::select(analysis, self.top.as_deref(), &self.params)
    }
}

pub(crate) fn run(analysis: &Analysis, options: &BuildOptions) -> Result<()> {
    let target = options.target(analysis)?;
    if options.board.is_some()
        && analysis.instance().is_some()
        && target.mode == InstanceMode::Template
    {
        return Err(board::error(
            "board constraints require a concrete instance",
        ));
    }
    let mut bundle = Bundle::emit(analysis, options, target)?;
    // Validate configured images against fixed hardware before publishing.
    // An open generic template has no single memory width or depth.
    let fixed = bundle.target.mode == InstanceMode::Concrete
        || bundle.report.interface.parameters.is_empty();
    let check_images = fixed
        && bundle
            .report
            .memory_images
            .iter()
            .any(|image| analysis.resources.source(&image.file) != ResourceSource::Declaration);
    if options.board.is_some() || check_images {
        let design =
            synthesis::specialize(analysis, bundle.selected_top(), &bundle.target.parameters)
                .map_err(|e| match e.code.as_deref() {
                    Some("E_SYNTH") if options.board.is_some() => board::error(e.message),
                    Some("E_SYNTH") => error(e.message),
                    _ => e,
                })?;
        if let Some(path) = &options.board {
            bundle.attach_board(path, &synthesis::port_widths(&design))?;
        }
    }
    bundle.publish(&analysis.snapshot, options, analysis.protected())
}

fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_BUILD", message)
}

// File stems, report fields and tool arguments use raw hardware names.
// A keyword needs an escape in the SV source but stays bare here.
fn identifier(name: &str) -> bool {
    syl_sv_names::is_simple_identifier(name) || syl_sv_names::is_reserved(name)
}

struct Bundle {
    target: Target,
    report: BuildReport,
    sv: EmittedSvBundle,
    files: Vec<(String, String)>,
    protected: Vec<PathBuf>,
}

impl Bundle {
    fn selected_top(&self) -> &str {
        self.target.top.as_deref().unwrap_or(&self.report.top)
    }

    fn emit(analysis: &Analysis, options: &BuildOptions, target: Target) -> Result<Self> {
        let snapshot = &analysis.snapshot;
        let selector = target
            .top
            .as_deref()
            .ok_or_else(|| error("expected --top or --instance"))?;
        let hwir = snapshot
            .hwir()
            .ok_or_else(|| error("missing hardware graph"))?;
        let selection = hwir
            .select_top(selector)
            .map_err(|e| error(e.to_string()))?;
        analysis
            .resources
            .validate(&selection)
            .map_err(crate::instance::diagnostic)?;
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
        let sv = target
            .backend()
            .emit_top_files_with_options(
                hwir,
                selector,
                &EmitOptions::new().with_source_comments(options.source_comments),
                Some(&SourceLookup(snapshot.source_map())),
            )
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
                    effective_width: target.port_widths.get(port.name()).copied(),
                    role: Role::from_domain(domain.is_clock(), domain.reset())?,
                    domain: domain.name().map(str::to_owned),
                    documentation: port.doc().map(str::to_owned),
                })
            })
            .collect::<Result<_>>()?;
        let mut files = imports.files;
        let report = BuildReport {
            schema_version: 1,
            mode: target.mode,
            parameters: target.parameters.clone(),
            synthesis: None,
            board: None,
            place_route: None,
            top: top.name().into(),
            modules: sv
                .files()
                .iter()
                .map(|file| file.module_name().into())
                .collect(),
            bindings: imports.bindings,
            memory_images: Vec::new(),
            filelist: files
                .iter()
                .map(|(name, _)| name.clone())
                .chain(sv.filelist().lines().map(str::to_owned))
                .collect(),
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
            report.interface.markdown(&report.top, &target),
        ));
        let mut bundle = Self {
            target,
            report,
            sv,
            files,
            protected: imports.protected,
        };
        bundle.attach_images(analysis, selection.memory_init_files(), |name, message| {
            let Some(origin) = selection.memory_init_origin(name) else {
                return error(message);
            };
            let span = Span::new_in(origin.source(), origin.span_start(), origin.span_end());
            analysis.image_error(name, span, message, "E_BUILD")
        })?;
        Ok(bundle)
    }

    // Tool staging and publication consume the exact same emitted RTL.
    fn artifacts(&self) -> impl Iterator<Item = (&str, &str)> {
        self.sv
            .files()
            .iter()
            .map(|f| (f.file_name(), f.content()))
            .chain(
                self.files
                    .iter()
                    .map(|(name, text)| (name.as_str(), text.as_str())),
            )
    }

    fn publish<'a>(
        self,
        snapshot: &AnalysisSnapshot,
        options: &BuildOptions,
        protected: impl Iterator<Item = &'a Path>,
    ) -> Result<()> {
        self.report.validate()?;
        let json = self.report.render(true)?;
        let dir = &options.out_dir;
        fs::create_dir_all(dir)
            .map_err(|e| cli_error("E_IO", format!("cannot create {}: {e}", dir.display())))?;
        image::prepare_directories(dir, &self.report.memory_images)?;
        let mut outputs: Vec<_> = self
            .artifacts()
            .map(|(name, text)| (dir.join(name), text))
            .collect();
        let map;
        if let Some(path) = &options.source_map {
            let directory = dir.canonicalize().map_err(project_error_io)?;
            map = Artifact::Split(&self.sv).json(
                snapshot.source_map(),
                Some(&directory),
                &self.target,
                options.source_comments,
            )?;
            outputs.push((path.clone(), map.as_str()));
        }
        outputs.push((dir.join("report.json"), json.as_str()));
        for (path, _) in &outputs {
            match fs::symlink_metadata(path) {
                Ok(meta) if !meta.is_file() => {
                    return Err(error(format!(
                        "refusing non-regular output {}",
                        path.display()
                    )));
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(project_error_io(e)),
                _ => {}
            }
        }
        let mut inputs = protected.collect::<Vec<_>>();
        inputs.extend(self.protected.iter().map(PathBuf::as_path));
        write_outputs(outputs, inputs.into_iter())?;
        if options.json {
            write_stdout(&json)
        } else {
            write_stdout(&self.report.render(false)?)
        }
    }
}
