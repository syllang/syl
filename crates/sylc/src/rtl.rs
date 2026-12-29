//! Project a validated instance onto the data needed by RTL consumers.
//! The unconfigured command line continues to emit overridable templates.
use crate::{cli_error, instance, project::Analysis};
use std::collections::BTreeMap;
use syl_emit::SystemVerilogBackend;
use syl_session::{
    hardware::Bindings,
    instance::{Instance, InstanceMode},
};
use syl_span::Diagnostic;

pub(crate) fn template() -> InstanceMode {
    InstanceMode::Template
}

pub(crate) struct Target {
    pub(crate) top: Option<String>,
    pub(crate) mode: InstanceMode,
    pub(crate) parameters: Bindings,
    pub(crate) port_widths: BTreeMap<String, u64>,
}

impl Target {
    pub(crate) fn select(
        analysis: &Analysis,
        top: Option<&str>,
        params: &[String],
    ) -> Result<Self, Box<Diagnostic>> {
        if let Some(saved) = analysis.instance() {
            if top.is_some() || !params.is_empty() {
                return Err(cli_error("E_CLI", "cannot override a saved instance"));
            }
            return Ok(Self::from(saved));
        }
        if params.is_empty() {
            return Ok(Self::template(top));
        }
        let top = top.ok_or_else(|| cli_error("E_CLI", "--param requires --top"))?;
        let selected = instance::resolve(analysis, top, params, InstanceMode::Concrete)?;
        Ok(Self::from(&selected))
    }

    pub(crate) fn template(top: Option<&str>) -> Self {
        Self {
            top: top.map(str::to_owned),
            mode: InstanceMode::Template,
            parameters: Bindings::new(),
            port_widths: BTreeMap::new(),
        }
    }

    pub(crate) fn backend(&self) -> SystemVerilogBackend {
        let backend = SystemVerilogBackend::new();
        match self.mode {
            InstanceMode::Concrete => backend.with_top_parameters(self.parameters.clone()),
            InstanceMode::Template => backend,
        }
    }
}

impl From<&Instance> for Target {
    fn from(instance: &Instance) -> Self {
        Self {
            top: Some(instance.top().to_owned()),
            mode: instance.mode(),
            parameters: instance.parameters().clone(),
            port_widths: instance.port_widths().clone(),
        }
    }
}
