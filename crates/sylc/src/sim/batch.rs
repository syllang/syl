use super::*;
use syl_sim::gpu_cuda::{CudaCache, KernelMode};

pub(super) fn run(
    snapshot: &syl_session::AnalysisSnapshot,
    design: &SimDesign,
    args: &SimArgs,
    protected: &[&Path],
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<bool> {
    if args.threads == Some(0) {
        return Err(error("--threads must be at least 1"));
    }
    if args.no_gpu_cache && args.gpu_cache_dir.is_some() {
        return Err(error("--gpu-cache-dir conflicts with --no-gpu-cache"));
    }
    let trace = args.stimulus.is_some() || args.vcd.is_some() || args.models.enabled();
    let batch_option = [
        (args.replay_vcd.is_some(), "--replay-vcd"),
        (args.seed.is_some(), "--seed"),
        (args.batch.is_some(), "--batch"),
        (args.threads.is_some(), "--threads"),
        (args.cpu_mode.is_some(), "--cpu-mode"),
        (args.gpu_mode.is_some(), "--gpu-mode"),
        (args.gpu_cache_dir.is_some(), "--gpu-cache-dir"),
        (args.no_gpu_cache, "--no-gpu-cache"),
    ]
    .into_iter()
    .find_map(|(present, name)| present.then_some(name));
    if args.models.enabled() {
        if let Some(flag) = batch_option {
            return Err(error(format!("{flag} conflicts with simulation models")));
        }
        if !matches!(args.backend.as_deref(), None | Some("auto" | "cpu-ref")) {
            return Err(error("simulation models require --backend auto or cpu-ref"));
        }
    }
    if trace && let Some(flag) = batch_option {
        return Err(error(format!("{flag} conflicts with --stimulus and --vcd")));
    }
    let replay = args
        .replay_vcd
        .as_deref()
        .map(|path| wave_destination(path, protected))
        .transpose()?;

    let batch = args.batch.unwrap_or(1);
    let reference_trace = trace || (args.backend.is_none() && batch_option.is_none());
    let state_mode = if reference_trace || args.fail_on_x || args.strict_unique {
        StateMode::FourState
    } else {
        StateMode::TwoState
    };
    let cache = if args.no_gpu_cache {
        CudaCache::Disabled
    } else {
        args.gpu_cache_dir
            .as_deref()
            .map_or(CudaCache::Default, CudaCache::Directory)
    };
    let choice = match args.backend.as_deref() {
        Some("cpu-ref") => SimBackendChoice::CpuRef,
        Some("cpu-jit") => SimBackendChoice::CpuJit,
        Some("cpu-simd") => SimBackendChoice::CpuSimd,
        Some("gpu-cuda") => SimBackendChoice::GpuCuda,
        _ => SimBackendChoice::Auto,
    };
    let gpu_mode = match args.gpu_mode.as_deref() {
        Some("batch") => GpuKernelMode::Batch,
        Some("family") => GpuKernelMode::Family,
        _ => GpuKernelMode::Auto,
    };
    let request = BackendRequest {
        choice,
        cpu_mode: args.cpu_mode.unwrap_or_default(),
        gpu_mode,
        batch,
        cycles: args.cycles,
        state_mode,
        stimulus: args.stimulus.is_some(),
        direct_vcd: args.vcd.is_some(),
        strict_unique: args.strict_unique,
        fail_on_x: args.fail_on_x,
        ..Default::default()
    };
    let plan = select_local_backend(design, &request, cache).map_err(error)?;
    if reference_trace {
        return Ok(false);
    }
    let seed = args.seed.unwrap_or(0);
    let threads = args
        .threads
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, usize::from));
    let result = plan
        .run_with_replay(seed, threads, || {
            replay
                .map(|destination| {
                    let file = destination
                        .open()
                        .map_err(|e| RuntimeError::Invalid(e.to_string()))?;
                    crate::trace::with_provenance(BufWriter::new(file), snapshot, design)
                        .map_err(|e| RuntimeError::Invalid(e.to_string()))
                })
                .transpose()
        })
        .map_err(runtime)?;
    let logs = result.replay_logs.iter().try_for_each(write_stdout_line);
    if let Some((coordinate, failure)) = result.failure {
        if let Err(error) = logs {
            diagnostics.push(*error);
        }
        return Err(located(
            failure.span,
            format!(
                "batch {}, {failure} (assert {})",
                coordinate.batch, coordinate.assert_id.0
            ),
        ));
    }
    logs?;
    let backend = match plan.selection.backend {
        ResolvedBackend::CpuRef => "cpu-ref",
        ResolvedBackend::CpuJit => "cpu-jit",
        ResolvedBackend::CpuSimd => "cpu-simd",
        ResolvedBackend::GpuCuda(KernelMode::BatchPerThread) => "gpu-cuda/batch",
        ResolvedBackend::GpuCuda(KernelMode::InstanceFamilyParallel) => "gpu-cuda/family",
    };
    let cache = match result.cache_hit {
        Some(true) => " cache=hit",
        Some(false) => " cache=miss",
        None => "",
    };
    let reason = if choice == SimBackendChoice::Auto {
        let mut detail = format!(" reason={:?}", plan.selection.reason);
        if let Some(e) = plan.fallback_error() {
            detail.push_str(&format!(" fallback_error={e:?}"));
        }
        detail
    } else {
        String::new()
    };
    write_stdout_line(format_args!(
        "{} backend={backend} batch={batch} cycles={} seed={seed} digest={}{cache}{reason}",
        design.instances[0].source.path, args.cycles, result.digest
    ))?;
    Ok(true)
}
