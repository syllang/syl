//! Shared by the ignored session and CLI benchmarks. Select the same input
//! directory at run time without changing either revision's embedded library.

use std::path::PathBuf;
use std::time::Duration;

pub(super) const SAMPLES: usize = 7;
pub(super) const IDE_SAMPLES: usize = 21;

pub(super) fn workspace_root() -> PathBuf {
    std::env::var_os("SYL_PERF_WORKSPACE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .canonicalize()
        .expect("benchmark workspace")
}

pub(super) fn stats(samples: &[Duration]) -> String {
    let mut ordered = samples.to_vec();
    ordered.sort_unstable();
    let rank = |percent: usize| ordered[((ordered.len() - 1) * percent + 50) / 100];
    // Preserve the standalone tests' compact output. The comparison tool
    // also needs the individual measurements in their original order.
    let raw = if std::env::var("SYL_PERF_RAW").is_ok_and(|value| value == "1") {
        // Some cached editor lookups finish in less than one microsecond.
        let samples: Vec<_> = samples.iter().map(Duration::as_nanos).collect();
        format!(",\"samples_ns\":{samples:?}")
    } else {
        String::new()
    };
    format!(
        "{{\"n\":{},\"p50\":{},\"p95\":{}{raw}}}",
        ordered.len(),
        rank(50).as_micros(),
        rank(95).as_micros()
    )
}
