use std::{path::{Path, PathBuf}, process::Command, time::Instant};

use serde_json::{Value, json};
use syl_sim::{
    BatchOptions, ResolvedBackend, SimDesign, run_batch,
    gpu_cuda::{CodegenOptions, CudaCache, KernelMode, compile_cuda_executable, try_generate_cuda},
};

use crate::{Result, Trace, ns};

pub struct Cuda {
    path: PathBuf,
    launches: usize,
}

pub fn cache_pair(
    design: &SimDesign,
    cache_dir: &Path,
    batch: usize,
    cycles: usize,
    seed: u64,
    digest: u64,
) -> Result<[Value; 2]> {
    let mut reports = [Value::Null, Value::Null];
    for (expected_hit, report) in [false, true].into_iter().zip(&mut reports) {
        let timer = Instant::now();
        let result = run_batch(
            design,
            ResolvedBackend::GpuCuda(KernelMode::BatchPerThread),
            BatchOptions {
                batch, cycles: cycles as u64, seed, cache: CudaCache::Directory(cache_dir),
                ..BatchOptions::default()
            },
        )?;
        *report = json!({
            "wall_ns": ns(timer), "compile_ms": result.compile_ms, "kernel_ms": result.kernel_ms,
            "cache_hit": result.cache_hit, "expected_cache_hit": expected_hit,
            "digest": result.digest, "expected_digest": digest,
            "status": if result.cache_hit == Some(expected_hit)
                && result.failure.is_none() && result.digest == digest { "pass" } else { "incorrect" }
        });
    }
    Ok(reports)
}

impl Cuda {
    pub(super) fn executable(&self) -> &Path {
        &self.path
    }

    pub fn build(design: &SimDesign, path: &Path) -> Result<(Self, Value)> {
        let timer = Instant::now();
        let generated = try_generate_cuda(design, CodegenOptions::default())?;
        let codegen_ns = ns(timer);
        let timer = Instant::now();
        let path = compile_cuda_executable(&generated.source, path)?;
        let compile_ns = ns(timer);
        Ok((Self { path, launches: 0 }, json!({
            "codegen_ns": codegen_ns, "compile_ns": compile_ns,
            "generated_bytes": generated.source.len()
        })))
    }

    pub fn run(
        &mut self,
        batch: usize,
        cycles: usize,
        seed: u64,
        mode: &str,
    ) -> Result<(Option<Trace>, Value)> {
        let timer = Instant::now();
        let out = Command::new(&self.path)
            .args([batch.to_string(), cycles.to_string(), "128".into(), mode.into(), seed.to_string()])
            .output()?;
        let received_ns = ns(timer);
        if !out.status.success() {
            return Err(format!("CUDA runner {}: {}", out.status, String::from_utf8_lossy(&out.stderr)).into());
        }
        let mut result: Value = serde_json::from_slice(&out.stdout)?;
        if result["batch"].as_u64() != Some(batch as u64)
            || result["cycles"].as_u64() != Some(cycles as u64)
            || ["fail_batch", "fail_cycle", "fail_assert"].iter().any(|k| result.get(*k) != Some(&Value::Null))
            || ["elapsed_ms", "h2d_ms", "d2h_ms", "reduction_ms"].iter().any(|k| {
                !result[k].as_f64().is_some_and(|ms| ms.is_finite() && ms >= 0.0)
            })
            || result["digest"].as_u64().is_none()
        {
            return Err(format!("unexpected CUDA summary: {result}").into());
        }
        let raw = result.as_object_mut().ok_or("invalid CUDA summary")?
            .remove("samples").ok_or("missing CUDA samples")?;
        let mut trace = None;
        if mode == "trace" {
            let raw = raw.as_array().ok_or("invalid CUDA samples")?;
            if raw.len() != cycles * batch * 2 {
                return Err(format!("unexpected CUDA sample count: {}", raw.len()).into());
            }
            let mut t = Trace::new(batch, cycles, timer);
            for cycle in 0..cycles {
                for lane in 0..batch {
                    let index = cycle * 2 * batch + lane;
                    let observed = raw[index].as_u64().ok_or("invalid CUDA observed")?;
                    let marker = raw[index + batch].as_u64().ok_or("invalid CUDA marker")?;
                    t.put(true, cycle, lane, [observed, marker], received_ns);
                }
            }
            trace = Some(t);
        } else if !raw.as_array().is_some_and(Vec::is_empty) {
            return Err("unexpected CUDA summary samples".into());
        }
        result["runner_wall_ns"] = json!(received_ns);
        result["executable_reused"] = json!(self.launches != 0);
        result["h2d_bytes"] = json!(16);
        self.launches += 1;
        Ok((trace, result))
    }
}
