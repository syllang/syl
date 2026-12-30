//! Each command chooses the least expensive project stage it needs.

use crate::{
    Report, build,
    cli::{CliInvocation, RunMode},
    csr, deps, emit, formal, import_sv, inspect, plan,
    project::{InputKind, ResolvedProject, missing_graph},
    runner, sim, trace, workflow,
};
use std::path::Path;
use syl_sim::SimDesign;
use syl_span::Diagnostic;

pub(crate) fn run(
    invocation: CliInvocation,
    cwd: &Path,
    report: &mut Report,
) -> Result<(), Box<Diagnostic>> {
    let CliInvocation {
        common,
        mode,
        inputs,
    } = invocation;
    let kind = match mode {
        RunMode::Csr(_) | RunMode::ImportSv(_) => InputKind::Ip,
        _ => InputKind::Syl,
    };
    let resolve = || ResolvedProject::resolve(&common, inputs.clone(), cwd, kind);
    match mode {
        RunMode::Csr(args) => csr::run(&args, report, resolve()?.protected()),
        // Explicit acquisition must also work when the lock is absent or stale.
        RunMode::Deps(options) => deps::run(&options, common.manifest.as_deref(), cwd),
        RunMode::Capabilities(options) => {
            crate::output::write_stdout(&crate::capabilities::render(&options))
        }
        RunMode::Explain(options) => {
            crate::output::write_stdout(&crate::explain::render(&options)?)
        }
        RunMode::Init(path) => workflow::init(&path),
        RunMode::ImportSv(options) => {
            let project = resolve()?;
            import_sv::run(&options, &project.inputs, project.protected())
        }
        RunMode::Fmt(check) => {
            let mut project = resolve()?;
            // Only fmt defaults to the current directory without a manifest.
            if project.inputs.is_empty() && project.manifest.is_none() {
                project.inputs.push(cwd.to_owned());
            }
            workflow::format(&project, check)
        }
        RunMode::Trace(args) if args.requires_analysis(&common) => {
            resolve()?.with_analysis(report, |analysis, _| trace::linked(&args, analysis))
        }
        RunMode::Trace(args) => trace::raw(&args, &common),
        RunMode::Check(options) => {
            resolve()?.with_analysis(report, |analysis, _| options.run(analysis))
        }
        RunMode::Instance(options) => {
            resolve()?.with_analysis(report, |analysis, _| options.run(analysis))
        }
        RunMode::Fix(options) => crate::fix::run(resolve, &options, report),
        RunMode::Report(options) => build::report(&options),
        RunMode::Build(options) => {
            resolve()?.with_analysis(report, |analysis, _| build::run(analysis, &options))
        }
        RunMode::Synth(options) => {
            resolve()?.with_analysis(report, |analysis, _| build::synthesize(analysis, &options))
        }
        RunMode::Inspect(options) => {
            resolve()?.with_analysis(report, |analysis, _| inspect::run(&options, analysis))
        }
        RunMode::Emit(output) => {
            resolve()?.with_analysis(report, |analysis, _| emit::run(analysis, output))
        }
        RunMode::Test(options) => resolve()?.with_analysis(report, |analysis, report| {
            if let Some(path) = options.bench.plan.as_deref() {
                return plan::run(analysis, &options, path);
            }
            let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
            // A transitive import can bring in a dependency's private tests.
            let dependency_sources = analysis.dependency_sources();
            runner::run(
                &options,
                common.machine,
                report,
                hwir.modules()
                    .iter()
                    .filter(|module| !module.is_extern())
                    .filter(|module| {
                        module
                            .origin()
                            .is_none_or(|origin| !dependency_sources.contains(&origin.source()))
                    })
                    .map(|module| module.name()),
                |name| {
                    SimDesign::from_hwir_with_images(hwir, name, &Default::default(), |d| {
                        analysis.read_image(d)
                    })
                    .map_err(Into::into)
                },
            )
        }),
        RunMode::Formal(command) => {
            resolve()?.with_analysis(report, |analysis, _| formal::run(analysis, &command))
        }
        RunMode::Case(path, options) => resolve()?.with_analysis(report, |analysis, _| {
            crate::case::run(analysis, &path, &options)
        }),
        RunMode::Sim(args) if args.interactive && common.machine => Err(crate::cli_error(
            "E_CLI",
            "--interactive conflicts with --machine",
        )),
        RunMode::Sim(args) => resolve()?.with_analysis(report, |analysis, report| {
            let hwir = analysis.snapshot.hwir().ok_or_else(missing_graph)?;
            let target =
                crate::instance::Concrete::select(analysis, args.top.as_deref(), &args.params)?;
            let top = target.top()?;
            analysis.validate_resources(top)?;
            let mut design = SimDesign::from_hwir_with_images(hwir, top, &target.parameters, |d| {
                analysis.read_image(d)
            })
            .map_err(|e| analysis.load_error(e))?;
            let overlays = sim::apply_memory_overlays(&mut design, &args.mem_init)?;
            sim::run(
                &analysis.snapshot,
                &design,
                &args,
                analysis
                    .protected()
                    .chain(args.stimulus.as_deref())
                    .chain(overlays),
                &mut report.diagnostics,
            )
        }),
    }
}
