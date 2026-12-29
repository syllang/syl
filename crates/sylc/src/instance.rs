//! CLI transport for the shared, snapshot-bound instance contract.
use crate::{
    cli_error,
    output::{write_outputs, write_stdout},
    project::Analysis,
};
use clap::Args;
use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
};
use syl_session::hardware::Bindings;
use syl_session::instance::{Instance, InstanceError, InstanceMode, parse_parameters};
use syl_span::Diagnostic;

type Result<T> = std::result::Result<T, Box<Diagnostic>>;

pub(crate) fn diagnostic(error: InstanceError) -> Box<Diagnostic> {
    match error {
        InstanceError::Diagnostic(diagnostic) => diagnostic,
        other => cli_error("E_CLI", other.to_string()),
    }
}

/// Preserve the path for output protection. The description has no authority
/// to select the workspace, supply source files, or change a search path.
pub(crate) struct Saved {
    path: PathBuf,
    description: Instance,
}

impl Saved {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).map_err(|e| {
            cli_error(
                "E_IO",
                format!("cannot read instance {}: {e}", path.display()),
            )
        })?;
        let description = serde_json::from_slice(&bytes)
            .map_err(|e| cli_error("E_CLI", format!("invalid instance {}: {e}", path.display())))?;
        Ok(Self {
            path: path.to_owned(),
            description,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn description(&self) -> &Instance {
        &self.description
    }

    pub(crate) fn verify(
        &mut self,
        snapshot: &syl_session::AnalysisSnapshot,
        resources: &syl_session::instance::ResourceInputs,
    ) -> Result<()> {
        self.description = self
            .description
            .verified_with_resources(snapshot, resources)
            .map_err(diagnostic)?;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Default, Args)]
pub(crate) struct CheckOptions {
    /// Check one concrete top in addition to the usual project checks.
    #[arg(long, value_name = "NAME", conflicts_with = "instance")]
    top: Option<String>,
    /// Bind one nat or bool parameter on the selected top.
    #[arg(
        long = "param",
        value_name = "K=V",
        requires = "top",
        conflicts_with = "instance"
    )]
    params: Vec<String>,
}

impl CheckOptions {
    pub(crate) fn run(&self, analysis: &Analysis) -> Result<()> {
        if let Some(top) = &self.top {
            resolve(analysis, top, &self.params, InstanceMode::Concrete)?;
        } else if analysis.instance().is_none()
            && analysis.resources.override_paths().next().is_some()
        {
            return Err(cli_error(
                "E_CLI",
                "check --resource requires --top or --instance",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct Export {
    /// Select a module name or an unambiguous dotted Syl path.
    #[arg(long, value_name = "NAME")]
    top: String,
    /// Set a nat or bool parameter. Source defaults fill in omitted values.
    #[arg(long = "param", value_name = "K=V", conflicts_with = "template")]
    params: Vec<String>,
    /// Leave parameters open for downstream specialization.
    #[arg(long)]
    template: bool,
    /// Write the instance to a file instead of stdout.
    #[arg(long, value_name = "PATH")]
    out: Option<PathBuf>,
    /// Write compact single-line JSON instead of indented JSON.
    #[arg(long)]
    json: bool,
}

impl Export {
    pub(crate) fn run(&self, analysis: &Analysis) -> Result<()> {
        let mode = if self.template {
            InstanceMode::Template
        } else {
            InstanceMode::Concrete
        };
        let instance = resolve(analysis, &self.top, &self.params, mode)?;
        let mut text = if self.json {
            serde_json::to_string(&instance)
        } else {
            serde_json::to_string_pretty(&instance)
        }
        .map_err(|err| cli_error("E_CLI", format!("cannot encode instance: {err}")))?;
        text.push('\n');
        if let Some(path) = &self.out {
            write_outputs(vec![(path.clone(), &text)], analysis.protected())
        } else {
            write_stdout(&text)
        }
    }
}

pub(crate) fn resolve(
    analysis: &Analysis,
    top: &str,
    params: &[String],
    mode: InstanceMode,
) -> Result<Instance> {
    if analysis.instance().is_some() {
        return Err(cli_error("E_CLI", "cannot override a saved instance"));
    }
    let bindings = parse_parameters(params).map_err(|e| cli_error("E_CLI", e))?;
    Instance::resolve_with_resources(
        &analysis.snapshot,
        top,
        &bindings,
        mode,
        &analysis.resources,
    )
    .map_err(diagnostic)
}

/// Commands that specialize hardware can accept a verified saved instance
/// or their usual explicit options. Inspection alone can infer a missing top.
pub(crate) struct Concrete<'a> {
    pub(crate) top: Option<&'a str>,
    pub(crate) parameters: Cow<'a, Bindings>,
}

impl<'a> Concrete<'a> {
    pub(crate) fn select(
        analysis: &'a Analysis,
        top: Option<&'a str>,
        params: &[String],
    ) -> Result<Self> {
        Self::load(analysis, top, params, "E_SIM", "E_SIM")
    }

    pub(crate) fn for_inspection(
        analysis: &'a Analysis,
        top: Option<&'a str>,
        params: &[String],
    ) -> Result<Self> {
        Self::load(analysis, top, params, "E_INSPECT_PARAM", "E_INSPECT")
    }

    fn load(
        analysis: &'a Analysis,
        top: Option<&'a str>,
        params: &[String],
        parse_code: &str,
        invalid_code: &str,
    ) -> Result<Self> {
        if let Some(instance) = analysis.concrete_instance()? {
            return Ok(Self {
                top: Some(instance.top()),
                parameters: Cow::Borrowed(instance.parameters()),
            });
        }
        let overrides = parse_parameters(params).map_err(|e| cli_error(parse_code, e))?;
        let parameters = analysis
            .specialize_overrides(top, &overrides, invalid_code)?
            .unwrap_or(overrides);
        Ok(Self {
            top,
            parameters: Cow::Owned(parameters),
        })
    }

    pub(crate) fn top(&self) -> Result<&'a str> {
        self.top
            .ok_or_else(|| cli_error("E_CLI", "expected --top or --instance"))
    }
}

impl Analysis<'_> {
    pub(super) fn concrete_instance(&self) -> Result<Option<&Instance>> {
        match self.instance() {
            Some(instance) if instance.mode() == InstanceMode::Template => Err(cli_error(
                "E_CLI",
                "this command requires a concrete instance. Export it without --template",
            )),
            instance => Ok(instance),
        }
    }

    /// Check explicit overrides on this snapshot. Leave ambiguous selectors
    /// and externally modeled tops to the consumer's own resolution path.
    pub(super) fn specialize_overrides(
        &self,
        top: Option<&str>,
        overrides: &Bindings,
        invalid_code: &str,
    ) -> Result<Option<Bindings>> {
        if overrides.is_empty() {
            return Ok(None);
        }
        let hw = self
            .snapshot
            .hwir()
            .ok_or_else(crate::project::missing_graph)?;
        // Only inspection can omit the selector and infer a unique root.
        let selected = top.or_else(|| match hw.root_modules().ok()?.as_slice() {
            [module] => Some(module.name()),
            _ => None,
        });
        let Some(name) = selected.filter(|name| hw.select_top(name).is_ok()) else {
            return Ok(None);
        };
        self.specialize_selected(name, overrides, invalid_code)
            .map(Some)
    }

    /// Evaluate a selected module's complete parameter set, including defaults.
    pub(super) fn specialize_selected(
        &self,
        name: &str,
        overrides: &Bindings,
        invalid_code: &str,
    ) -> Result<Bindings> {
        let (parameters, _) = syl_session::instance::specialize(&self.snapshot, name, overrides)
            .map_err(|e| match e {
                InstanceError::Invalid(reason) => cli_error(invalid_code, reason),
                other => diagnostic(other),
            })?;
        Ok(parameters)
    }
}
