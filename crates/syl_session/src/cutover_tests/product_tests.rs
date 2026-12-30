//! Public host probes for externally staged product builds. Run via
//! cpu-lab/bench/interactive.py. The normal suite requires no downstream files.

use crate::instance::{Instance, InstanceMode, parse_parameters};
use crate::{AnalysisHost, AnalysisSnapshot, DocumentUri, DocumentVersion, ProjectConfig};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Deserialize)]
struct Case {
    root: PathBuf,
    std_root: PathBuf,
    target: PathBuf,
    top: String,
    options: [Vec<String>; 2],
    contribution: PathBuf,
    body: [String; 2],
    signature: [String; 2],
    fault: [String; 2],
}

fn replace(text: &str, [before, after]: &[String; 2]) -> String {
    assert_ne!(before, after);
    assert_eq!(text.matches(before).count(), 1, "{before}");
    text.replace(before, after)
}

fn memory() -> Value {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let kib = |name| {
        status
            .lines()
            .find_map(|line| {
                line.strip_prefix(name)?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .expect("missing Linux memory counter")
    };
    json!({"rss_kib": kib("VmRSS:"), "hwm_kib": kib("VmHWM:")})
}

fn valid(s: &AnalysisSnapshot) {
    assert!(s.diagnostics().is_empty(), "{:?}", s.diagnostics());
    let diagnostics = s.semantic_diagnostics();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

fn counts(s: &AnalysisSnapshot) -> BTreeMap<&'static str, usize> {
    [
        "parsed_file",
        "owner_hir",
        "owner_tir",
        "owner_const_mir",
        "owner_map_ir",
        "owner_module_eir",
        "workspace_hir",
        "workspace_tir",
        "workspace_elaboration",
        "unit_elaboration",
    ]
    .into_iter()
    .map(|q| (q, s.execution_count(&format!("{q}("))))
    .collect()
}

impl Case {
    fn host(&self) -> AnalysisHost {
        let mut host = AnalysisHost::with_config(
            ProjectConfig::new()
                .with_package_root(self.root.clone())
                .with_std_root(self.std_root.clone()),
        );
        host.set_roots(vec![self.root.join(&self.target)]);
        host
    }

    fn resolve(&self, s: &AnalysisSnapshot, choice: usize) -> Instance {
        let overrides = parse_parameters(&self.options[choice]).unwrap();
        let instance = Instance::resolve(s, None, &self.top, &overrides, InstanceMode::Concrete)
            .expect("concrete top and DRC");
        assert_eq!(instance.overrides(), overrides);
        assert_eq!(instance.module(), self.top);
        assert!(!instance.port_widths().is_empty());
        instance
    }

    fn contribution(&self) -> (DocumentUri, String) {
        let path = self.root.join(&self.contribution);
        (
            DocumentUri::from_file_path(&path),
            fs::read_to_string(path).unwrap(),
        )
    }

    fn edit(&self, scenario: &str) -> Value {
        let (uri, source) = self.contribution();
        let mut host = self.host();
        host.open_document(uri.clone(), source.clone(), DocumentVersion::new(1));
        let before = host.snapshot().unwrap();
        valid(&before);
        let prior = self.resolve(&before, 0);
        let changed = replace(
            &source,
            match scenario {
                "body" => &self.body,
                "signature" => &self.signature,
                "fault" => &self.fault,
                _ => unreachable!(),
            },
        );
        let baseline = counts(&before);
        let started = Instant::now();
        host.update_document(&uri, changed).unwrap();
        let after = host.snapshot().unwrap();
        assert!(after.diagnostics().is_empty(), "{:?}", after.diagnostics());
        let diagnostics = after.semantic_diagnostics();
        let ns = started.elapsed().as_nanos();
        let mut delta = counts(&after);
        for (name, value) in &mut delta {
            *value -= baseline[name];
        }
        assert_eq!(delta["parsed_file"], 1);
        assert!(delta["workspace_elaboration"] + delta["unit_elaboration"] > 0);
        let file = after.file_by_uri(&uri).unwrap();
        assert_eq!(file.version().get(), 2);
        let result = if scenario == "fault" {
            let error = diagnostics
                .iter()
                .find(|d| {
                    d.code.as_deref() == Some("E_MIDDLE_DUPLICATE_HARDWARE_DRIVER")
                        && d.span.source == file.source_id()
                        && d.related
                            .iter()
                            .any(|r| r.span.source == file.source_id() && r.span != d.span)
                })
                .unwrap_or_else(|| panic!("missing driver diagnostic: {diagnostics:?}"));
            assert!(after.hwir().is_none());
            json!({"code": error.code, "primary": error.span.start, "related": error.related[0].span.start})
        } else {
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            let current = self.resolve(&after, 0);
            assert_ne!(prior.digest(), current.digest());
            assert!(prior.verify(&after, None).is_err());
            json!({"instance": current.digest(), "modules": after.hwir().unwrap().modules().len()})
        };
        json!({"samples_ns": [ns], "queries": delta, "result": result, "memory": memory()})
    }

    fn switch(&self) -> Value {
        let mut host = self.host();
        let snapshot = host.snapshot().unwrap();
        valid(&snapshot);
        let first = self.resolve(&snapshot, 0);
        let mut second = None;
        let mut samples = vec![];
        for index in 0..21 {
            let start = Instant::now();
            let choice = 1 - (index % 2);
            valid(&snapshot);
            let selected = self.resolve(&snapshot, choice);
            samples.push(start.elapsed().as_nanos());
            if choice == 0 {
                assert_eq!(first, selected);
            } else {
                assert_ne!(first.parameters(), selected.parameters());
                assert_eq!(second.get_or_insert_with(|| selected.clone()), &selected);
            }
        }
        let second = second.unwrap();
        first.verify(&snapshot, None).unwrap();
        second.verify(&snapshot, None).unwrap();
        let files: Vec<_> = snapshot
            .files()
            .iter()
            .filter_map(|f| f.path()?.strip_prefix(&self.root).ok())
            .collect();
        json!({"samples_ns": samples, "instances": [first, second], "files": files, "memory": memory()})
    }

    fn live(&self) -> Value {
        let (uri, source) = self.contribution();
        let body = replace(&source, &self.body);
        let signature = replace(&source, &self.signature);
        let mixed = replace(&body, &self.signature);
        let mut live = Vec::new();
        let start = Instant::now();
        for (index, text) in [source, body, signature, mixed].into_iter().enumerate() {
            let mut host = self.host();
            host.open_document(uri.clone(), text, DocumentVersion::new(1));
            let snapshot = host.snapshot().expect("live snapshot");
            valid(&snapshot);
            let selected = self.resolve(&snapshot, index % 2);
            live.push((host, snapshot, selected));
        }
        let ns = start.elapsed().as_nanos();
        let mem = memory();
        let mut digests = BTreeSet::new();
        for (index, (_, snapshot, record)) in live.iter().enumerate() {
            assert!(digests.insert(record.digest()));
            assert_eq!(self.resolve(snapshot, index % 2), *record);
            assert!(record.verify(&live[(index + 2) % 4].1, None).is_err());
        }
        json!({"samples_ns": [ns], "memory": mem, "digests": digests})
    }
}

#[test]
#[ignore = "needs a staged CPU product and Linux /proc"]
fn product_session() {
    let case: Case =
        serde_json::from_slice(&fs::read(std::env::var_os("SYL_CPU_CASE").unwrap()).unwrap())
            .unwrap();
    let scenario = std::env::var("SYL_CPU_SCENARIO").unwrap();
    let record = match scenario.as_str() {
        "switch" => case.switch(),
        "live" => case.live(),
        "body" | "signature" | "fault" => case.edit(&scenario),
        _ => panic!("unknown product scenario"),
    };
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!(
        "SYL_PERF_PRODUCT {}",
        json!({"profile": profile, "scenario": scenario, "record": record})
    );
}
