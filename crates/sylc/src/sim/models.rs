mod process;
mod protocol;

use super::{Result, error, located, runtime};
use process::Process;
use protocol::Client;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
use syl_sim::{ExternModel, InstanceId, SimDesign, Simulator, Value};

#[derive(Debug, PartialEq, Eq, clap::Args)]
pub(crate) struct ModelOptions {
    /// Run a trusted executable or .py file for this extern path (repeatable).
    #[arg(long = "extern-model", value_name = "TOP.INSTANCE=FILE")]
    externs: Vec<String>,
    /// Deadline for each model request including shutdown (default 5000 ms).
    #[arg(long, value_name = "MS")]
    model_timeout_ms: Option<u64>,
}

impl ModelOptions {
    pub(super) fn enabled(&self) -> bool {
        !self.externs.is_empty()
    }
}

pub(super) struct Bindings {
    externs: BTreeMap<InstanceId, PathBuf>,
    timeout: Duration,
}

impl Bindings {
    pub fn resolve(design: &SimDesign, args: &ModelOptions) -> Result<Self> {
        if args.model_timeout_ms.is_some() && !args.enabled() {
            return Err(error("--model-timeout-ms requires --extern-model"));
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
        Ok(Self { externs, timeout })
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.externs.values().map(PathBuf::as_path)
    }

    pub fn launch(&self, sim: &mut Simulator<'_>) -> Result<Models> {
        let mut models = Vec::new();
        let design = sim.design();
        for external in &design.externs {
            let id = external.instance;
            if let Some(path) = self.externs.get(&id) {
                let source = &design.instances[id.0].source;
                let process = Process::spawn(path, self.timeout).map_err(|e| {
                    located(
                        source.span(),
                        format!("cannot start model {}: {e}", path.display()),
                    )
                })?;
                let client = Client::init(process, design, external)
                    .map_err(|e| located(source.span(), format!("{}: {e}", source.path)))?;
                let model = Model(Rc::new(RefCell::new(client)));
                sim.register_extern(id, model.clone()).map_err(runtime)?;
                models.push((id, model));
            }
        }
        Ok(Models(models))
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
        self.0.borrow_mut().eval(inputs)
    }
}

// Simulator owns the callbacks. Retain handles only for explicit shutdown,
// so an invalid final reply or nonzero exit cannot produce a passing trace.
pub(super) struct Models(Vec<(InstanceId, Model)>);

impl Models {
    pub fn finish(self, design: &SimDesign) -> Result<()> {
        for (id, model) in self.0 {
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
