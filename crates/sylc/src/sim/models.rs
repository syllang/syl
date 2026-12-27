mod process;
mod protocol;
mod reference;

use super::{Result, error, located, runtime};
use process::Process;
use protocol::Client;
use reference::Reference;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
use syl_sim::{
    ExternModel, HwDirection, InstanceId, SignalId, SimDesign, SimExternInstance, Simulator, Value,
};

#[derive(Debug, PartialEq, Eq, clap::Args)]
pub(crate) struct ModelOptions {
    /// Bind a trusted JSON Lines v1 executable or Python 3 .py file to this extern (repeatable).
    #[arg(long = "extern-model", value_name = "TOP.INSTANCE=FILE")]
    externs: Vec<String>,
    /// Compare every settled top output with a trusted JSON Lines v1 executable or Python 3 .py file.
    #[arg(long, value_name = "FILE")]
    pub(super) reference_model: Option<PathBuf>,
    /// Deadline for each model request including shutdown (default 5000 ms).
    #[arg(long, value_name = "MS")]
    model_timeout_ms: Option<u64>,
}

impl ModelOptions {
    pub(super) fn enabled(&self) -> bool {
        !self.externs.is_empty() || self.reference_model.is_some()
    }
}

pub(super) struct Bindings {
    externs: BTreeMap<InstanceId, PathBuf>,
    reference: Option<PathBuf>,
    timeout: Duration,
}

impl Bindings {
    pub fn resolve(design: &SimDesign, args: &ModelOptions) -> Result<Self> {
        if args.model_timeout_ms.is_some() && !args.enabled() {
            return Err(error(
                "--model-timeout-ms requires --extern-model or --reference-model",
            ));
        }
        let timeout = Duration::from_millis(args.model_timeout_ms.unwrap_or(5000));
        if timeout.is_zero() {
            return Err(error("--model-timeout-ms must be at least 1"));
        }
        let mut externs = BTreeMap::new();
        for spec in &args.externs {
            let (path, file) = spec
                .split_once('=')
                .filter(|(name, file)| !name.is_empty() && !file.is_empty())
                .ok_or_else(|| {
                    error(format!(
                        "expected --extern-model TOP.INSTANCE=FILE, got {spec}"
                    ))
                })?;
            let id = design
                .externs
                .iter()
                .map(|e| e.instance)
                .find(|id| design.instances[id.0].source.path == path)
                .ok_or_else(|| error(format!("unknown extern instance {path}")))?;
            if externs.insert(id, model_file(Path::new(file))?).is_some() {
                return Err(error(format!("duplicate --extern-model for {path}")));
            }
        }
        // Validate every path before starting the first process.
        if args.enabled() {
            for external in &design.externs {
                if !externs.contains_key(&external.instance) {
                    let source = &design.instances[external.instance.0].source;
                    return Err(located(
                        source.span(),
                        format!("missing --extern-model for {}", source.path),
                    ));
                }
            }
        }
        let reference = args
            .reference_model
            .as_deref()
            .map(model_file)
            .transpose()?;
        if reference.is_some()
            && !design
                .top_ports()
                .iter()
                .any(|p| p.direction != HwDirection::In)
        {
            return Err(error("--reference-model requires at least one top output"));
        }
        Ok(Self {
            externs,
            reference,
            timeout,
        })
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.externs
            .values()
            .chain(&self.reference)
            .map(PathBuf::as_path)
    }

    pub fn launch(&self, sim: &mut Simulator<'_>) -> Result<Models> {
        let mut handles = Vec::new();
        let mut reference = None;
        let design = sim.design();
        let externs = design.externs.iter().filter_map(|e| {
            self.externs
                .get(&e.instance)
                .map(|file| (Target::Extern(e), file))
        });
        let top = self.reference.iter().map(|file| (Target::Reference, file));
        for (target, path) in externs.chain(top) {
            let id = target.id();
            let source = &design.instances[id.0].source;
            let process = Process::spawn(path, self.timeout).map_err(|e| {
                located(
                    source.span(),
                    format!("cannot start model {}: {e}", path.display()),
                )
            })?;
            let client = Client::init(process, sim, target)
                .map_err(|e| located(source.span(), format!("{}: {e}", source.path)))?;
            let model = Model(Rc::new(RefCell::new(client)));
            match target {
                Target::Extern(_) => sim.register_extern(id, model.clone()).map_err(runtime)?,
                Target::Reference => reference = Some(Reference::new(model.clone(), design)),
            }
            handles.push((id, model));
        }
        Ok(Models { handles, reference })
    }
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Extern(&'a SimExternInstance),
    Reference,
}

impl Target<'_> {
    fn id(self) -> InstanceId {
        match self {
            Self::Extern(external) => external.instance,
            Self::Reference => InstanceId(0),
        }
    }
}

fn model_file(path: &Path) -> Result<PathBuf> {
    // Resolve even a bare executable name as a file in the working directory,
    // never as a shell command or an implicit PATH lookup.
    let file = path
        .canonicalize()
        .map_err(|e| error(format!("model {}: {e}", path.display())))?;
    if !file.is_file() {
        return Err(error(format!("model {} is not a file", path.display())));
    }
    Ok(file)
}

#[derive(Clone)]
struct Model(Rc<RefCell<Client>>);

impl ExternModel for Model {
    fn eval(
        &mut self,
        inputs: &BTreeMap<String, Value>,
    ) -> std::result::Result<BTreeMap<String, Value>, String> {
        self.0.borrow_mut().eval(inputs, None)
    }
}

// Simulator owns the callbacks. Retain handles only for explicit shutdown,
// so an invalid final reply or nonzero exit cannot produce a passing trace.
pub(super) struct Models {
    handles: Vec<(InstanceId, Model)>,
    reference: Option<Reference>,
}

#[derive(serde::Serialize)]
pub(super) struct Sample {
    pub step: u64,
    pub phase: &'static str,
    pub cycle: u64,
    pub time: u64,
}

impl Models {
    pub fn driven(&mut self, id: SignalId, value: &Value) {
        if let Some(reference) = &mut self.reference {
            reference.driven(id, value);
        }
    }

    pub fn compare(&mut self, sim: &Simulator<'_>, sample: Sample) -> Result<()> {
        if let Some(reference) = &mut self.reference {
            reference.compare(sim, sample)?;
        }
        Ok(())
    }

    pub fn finish(self, design: &SimDesign) -> Result<()> {
        for (id, model) in self.handles {
            let source = &design.instances[id.0].source;
            model
                .0
                .borrow_mut()
                .finish()
                .map_err(|e| located(source.span(), format!("{}: {e}", source.path)))?;
        }
        Ok(())
    }
}
