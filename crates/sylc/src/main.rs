mod cli;
mod diagnostics;
mod invocation;
mod runner;
mod sim;
mod workflow;

use cli::{CliInvocation, RunMode, SylcApp};
use diagnostics::{DiagnosticRenderer, project_error};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use syl_emit::{EmitOptions, SourceLocation, SourceLocationLookup, SystemVerilogBackend};
use syl_session::{AnalysisHost, FsVfs, ProjectConfig, ProjectManifest, Vfs};
use syl_span::{Diagnostic, DiagnosticSeverity, SourceMap, Span};

fn main() -> ExitCode {
    let app = SylcApp::parse();
    let format = app.common.diagnostics_format;
    let cwd = env::current_dir();
    let display_base = cwd.as_deref().unwrap_or(Path::new("."));
    let mut report = Report::default();
    let result = app
        .into_invocation()
        .map_err(|err| cli_error("E_CLI", err))
        .and_then(|invocation| {
            let cwd = cwd.as_ref().map_err(|err| {
                cli_error("E_IO", format!("failed to read current directory: {err}"))
            })?;
            run(invocation, cwd, &mut report)
        });
    if let Err(diagnostic) = result {
        report.diagnostics.push(*diagnostic);
    }
    let renderer = DiagnosticRenderer::new(&report.source_map, display_base);
    let output = renderer.render(format, &report.diagnostics);
    let write_failed = io::stderr().lock().write_all(output.as_bytes()).is_err();
    if report.has_errors() || write_failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[derive(Default)]
struct Report {
    source_map: SourceMap,
    diagnostics: Vec<Diagnostic>,
}
impl Report {
    fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error)
    }
}

fn run(invocation: CliInvocation, cwd: &Path, report: &mut Report) -> Result<(), Box<Diagnostic>> {
    if let RunMode::Init(path) = &invocation.mode {
        return workflow::init(path);
    }
    let manifest = resolve_manifest(&invocation, cwd)?;
    let mut config = manifest.as_ref().map_or_else(
        || ProjectConfig::new().with_workspace_root(cwd.into()),
        ProjectManifest::to_project_config,
    );
    let std_roots = merged_roots(&invocation.common.std_roots, config.std_roots(), cwd)?;
    let package_roots = merged_roots(
        &invocation.common.package_roots,
        config.package_roots(),
        cwd,
    )?;
    config = ProjectConfig::builder()
        .workspace_roots(config.workspace_roots().to_vec())
        .std_roots(std_roots)
        .no_std(invocation.common.no_std)
        .package_roots(package_roots)
        .build();
    let inputs = if !invocation.inputs.is_empty() {
        invocation.inputs
    } else if let Some(manifest) = &manifest {
        manifest.workspace_roots().to_vec()
    } else if matches!(invocation.mode, RunMode::Fmt(_)) {
        vec![cwd.to_owned()]
    } else {
        Vec::new()
    };
    if inputs.is_empty() {
        return Err(cli_error(
            "E_CLI",
            "no input files specified and no workspace roots available; pass FILE_OR_DIR or configure syl.toml",
        ));
    }
    if let RunMode::Fmt(check) = invocation.mode {
        return workflow::format(&inputs, check);
    }
    let mut host = AnalysisHost::with_config(config);
    if let Some(manifest) = &manifest {
        host.load_manifest_opaque_summaries(manifest)
            .map_err(project_error)?;
    }
    let snapshot = host.load(&inputs).map_err(project_error)?;
    report.source_map = snapshot.source_map().clone();
    report.diagnostics.extend_from_slice(snapshot.diagnostics());
    if !report.has_errors() {
        report.diagnostics.extend(snapshot.semantic_diagnostics());
    }
    if report.has_errors() || matches!(invocation.mode, RunMode::Check) {
        return Ok(());
    }
    let hwir = snapshot.hwir().ok_or_else(|| {
        cli_error(
            "E_EMIT",
            "clean analysis snapshot did not produce a hardware graph",
        )
    })?;
    if let RunMode::Test(options) = invocation.mode {
        return runner::run(
            &options,
            hwir.modules()
                .iter()
                .filter(|m| !m.is_extern())
                .map(|m| m.name()),
            |name| syl_sim::SimDesign::from_hwir(hwir, name, &Default::default()),
        );
    }
    let protected = snapshot
        .files()
        .iter()
        .filter_map(|f| f.path())
        .chain(inputs.iter().map(PathBuf::as_path))
        .chain(manifest.iter().map(ProjectManifest::manifest_path))
        .chain(
            manifest
                .iter()
                .flat_map(|m| m.opaque_summary_paths())
                .map(PathBuf::as_path),
        );
    if let RunMode::Sim(args) = invocation.mode {
        let params = sim::parameters(&args.params)?;
        let mut design =
            syl_sim::SimDesign::from_hwir(hwir, &args.top, &params).map_err(sim::design_error)?;
        let mut images = design
            .memories
            .iter()
            .filter_map(|m| m.init_file.as_ref().map(PathBuf::from))
            .collect::<Vec<_>>();
        for spec in &args.mem_init {
            let (path, file) = spec.split_once('=').ok_or_else(|| {
                cli_error(
                    "E_SIM",
                    format!("expected --mem-init MEMORY=FILE, got {spec}"),
                )
            })?;
            let hex = std::fs::read_to_string(file)
                .map_err(|e| cli_error("E_SIM", format!("cannot read {file}: {e}")))?;
            design
                .load_memory_hex(path, &hex)
                .map_err(sim::design_error)?;
            images.push(PathBuf::from(file));
        }
        return sim::run(
            &design,
            &args,
            protected
                .chain(args.stimulus.as_deref())
                .chain(images.iter().map(PathBuf::as_path)),
            &mut report.diagnostics,
        );
    }
    let RunMode::Emit(output) = invocation.mode else {
        return Ok(());
    };
    let backend = SystemVerilogBackend::new();
    let options = EmitOptions::new().with_source_comments(output.source_comments);
    let lookup = SourceLookup(&report.source_map);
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
        return write_outputs(outputs, protected);
    }
    let verilog = backend
        .emit_with_options(hwir, &options, Some(&lookup))
        .map_err(|err| cli_error("E_EMIT", err.to_string()))?;
    if let Some(path) = output.out_path {
        write_outputs(vec![(path, &verilog)], protected)?;
    } else {
        io::stdout()
            .lock()
            .write_all(verilog.as_bytes())
            .map_err(|err| cli_error("E_IO", format!("failed to write stdout: {err}")))?;
    }
    Ok(())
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

/// Resolve an output destination even if its final file has yet to be created.
fn output_target(path: &Path) -> io::Result<PathBuf> {
    let mut destination = path.to_owned();
    loop {
        match fs::canonicalize(&destination) {
            Ok(target) => return Ok(target),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let parent = fs::canonicalize(parent)?;
        match fs::read_link(&destination) {
            Ok(target) => destination = parent.join(target),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let name = destination.file_name().ok_or(err)?;
                return Ok(parent.join(name));
            }
            Err(err) => return Err(err),
        }
    }
}

fn project_error_io(err: io::Error) -> Box<Diagnostic> {
    cli_error("E_IO", err.to_string())
}

/// Probe a path without reading its contents, or inspect the file we actually
/// opened for writing. Only the identity value survives the probe.
#[cfg(unix)]
fn file_identity(path: &Path, opened: Option<&fs::File>) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = match opened {
        Some(file) => file.metadata()?,
        None => fs::metadata(path)?,
    };
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_identity(path: &Path, opened: Option<&fs::File>) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    // Request metadata access only, including for directory inputs.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let probe;
    let file = match opened {
        Some(file) => file,
        None => {
            probe = fs::File::options()
                .access_mode(0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)?;
            &probe
        }
    };
    let info = winapi_util::file::information(file)?;
    Ok((info.volume_serial_number(), info.file_index()))
}

#[cfg(not(any(unix, windows)))]
fn file_identity(path: &Path, _opened: Option<&fs::File>) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// Preflight the entire bundle. Never reopen a checked file by name for truncation.
fn write_outputs<'a>(
    outputs: Vec<(PathBuf, &str)>,
    protected: impl Iterator<Item = &'a Path>,
) -> Result<(), Box<Diagnostic>> {
    use std::collections::{HashMap, HashSet};

    let conflict = |input: &Path| {
        cli_error(
            "E_CLI",
            format!("refusing to overwrite input {}", input.display()),
        )
    };
    let mut inputs = HashSet::new();
    let mut identities = HashMap::new();
    for input in protected {
        let canonical = fs::canonicalize(input).map_err(project_error_io)?;
        if inputs.insert(canonical) {
            identities.insert(file_identity(input, None).map_err(project_error_io)?, input);
        }
    }

    // Check all aliases, including a custom filelist, using metadata only.
    // A read-only source must report an input collision before any write open.
    let mut targets = HashSet::new();
    let mut existing = HashMap::new();
    let mut plan = Vec::new();
    for (path, text) in outputs {
        let target = output_target(&path).map_err(project_error_io)?;
        if inputs.contains(&target) {
            return Err(conflict(&target));
        }
        let collision = || {
            cli_error(
                "E_CLI",
                format!(
                    "output or filelist path collides with a generated module: {}",
                    path.display()
                ),
            )
        };
        if !targets.insert(target.clone()) {
            return Err(collision());
        }
        let exists = match file_identity(&target, None) {
            Ok(identity) => {
                if let Some(input) = identities.get(&identity) {
                    return Err(conflict(input));
                }
                if existing.insert(identity, plan.len()).is_some() {
                    return Err(collision());
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(project_error_io(err)),
        };
        plan.push((target, text, exists));
    }

    // Open one file at a time, without truncation. Recheck the open file
    // against the entire plan so a path swap cannot redirect the write.
    for (index, (target, text, exists)) in plan.into_iter().enumerate() {
        let mut file = fs::File::options()
            .write(true)
            .create_new(!exists)
            .open(&target)
            .map_err(project_error_io)?;
        let identity = file_identity(&target, Some(&file)).map_err(project_error_io)?;
        if let Some(input) = identities.get(&identity) {
            return Err(conflict(input));
        }
        if existing.get(&identity).copied() != exists.then_some(index) {
            return Err(cli_error(
                "E_CLI",
                format!("output changed during preflight: {}", target.display()),
            ));
        }
        if exists {
            file.set_len(0).map_err(project_error_io)?;
        }
        file.write_all(text.as_bytes()).map_err(|err| {
            cli_error(
                "E_IO",
                format!("failed to write {}: {err}", target.display()),
            )
        })?;
    }
    Ok(())
}

fn resolve_manifest(
    invocation: &CliInvocation,
    cwd: &Path,
) -> Result<Option<ProjectManifest>, Box<Diagnostic>> {
    if let Some(path) = &invocation.common.manifest {
        return ProjectManifest::load(path).map(Some).map_err(project_error);
    }
    if invocation.inputs.is_empty() {
        return ProjectManifest::discover_and_load(cwd).map_err(project_error);
    }
    let mut manifests = Vec::new();
    for input in &invocation.inputs {
        if let Some(path) = ProjectManifest::discover(input).map_err(project_error)?
            && !manifests.contains(&path)
        {
            manifests.push(path);
        }
    }
    if manifests.len() > 1 {
        return Err(cli_error(
            "E_CLI",
            format!(
                "inputs span multiple syl.toml manifests ({}); pass --manifest explicitly",
                manifests
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    manifests
        .first()
        .map(|path| ProjectManifest::load(path))
        .transpose()
        .map_err(project_error)
}

fn merged_roots(
    cli: &[PathBuf],
    manifest: &[PathBuf],
    cwd: &Path,
) -> Result<Vec<PathBuf>, Box<Diagnostic>> {
    let mut roots = Vec::new();
    let vfs = FsVfs::default();
    for root in cli.iter().chain(manifest) {
        let path = cwd.join(root);
        let path = if vfs.exists(&path) {
            vfs.canonicalize(&path).map_err(project_error)?
        } else {
            path
        };
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    Ok(roots)
}

fn cli_error(code: &str, message: impl Into<String>) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::new(Span::default(), message)
            .with_code(code)
            .with_source("sylc"),
    )
}
