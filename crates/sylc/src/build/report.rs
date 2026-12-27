//! Saved reports are data. Reading one never reloads a project, invokes tools or follows paths inside it.
use super::{
    Result, identifier,
    interface::{Interface, Role},
    synthesis::Synthesis,
    write_stdout,
};
use crate::cli_error;
use clap::Args;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};
use syl_span::Diagnostic;

#[derive(Debug, PartialEq, Eq, Args)]
pub(crate) struct ReportOptions {
    /// A report.json file or the directory containing it.
    #[arg(default_value = "build/report.json", value_name = "PATH")]
    path: PathBuf,
    /// Print a versioned JSON document to stdout.
    #[arg(long)]
    json: bool,
}

pub(crate) fn report(options: &ReportOptions) -> Result<()> {
    let report = BuildReport::read(&options.path)?;
    write_stdout(&report.render(options.json)?)
}

pub(super) fn error(message: impl Into<String>) -> Box<Diagnostic> {
    cli_error("E_REPORT", message)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BuildReport {
    pub schema_version: u32,
    pub top: String,
    /// Dependency order from the backend. Only the selected modules have generated SV.
    pub modules: Vec<String>,
    pub filelist: Vec<String>,
    pub interface: Interface,
    pub synthesis: Option<Synthesis>,
}

impl BuildReport {
    fn read(path: &Path) -> Result<Self> {
        let path = if path.is_dir() {
            path.join("report.json")
        } else {
            path.to_owned()
        };
        let bytes =
            fs::read(&path).map_err(|e| error(format!("cannot read {}: {e}", path.display())))?;
        let report: Self = serde_json::from_slice(&bytes)
            .map_err(|e| error(format!("invalid {}: {e}", path.display())))?;
        report.validate()?;
        Ok(report)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(error(format!(
                "unsupported report schema version {}",
                self.schema_version
            )));
        }
        if let Some(synthesis) = &self.synthesis {
            synthesis.validate(&self.interface)?;
        }
        let unique: BTreeSet<_> = self.modules.iter().collect();
        if !unique.contains(&self.top)
            || unique.len() != self.modules.len()
            || self.modules.iter().any(|name| !identifier(name))
            || !self
                .filelist
                .iter()
                .map(String::as_str)
                .eq(self.modules.iter().map(|m| format!("{m}.sv")))
        {
            return Err(error(
                "inconsistent top, modules or filelist in build report",
            ));
        }
        let mut names = BTreeSet::new();
        for parameter in &self.interface.parameters {
            if !identifier(&parameter.name) || !names.insert(&parameter.name) {
                return Err(error("invalid parameter in build report"));
            }
        }
        for port in &self.interface.ports {
            if !identifier(&port.name)
                || !names.insert(&port.name)
                || port
                    .domain
                    .as_deref()
                    .is_some_and(|d| d.contains(char::is_control))
            {
                return Err(error("invalid port in build report"));
            }
        }
        Ok(())
    }

    pub fn render(&self, json: bool) -> Result<String> {
        if json {
            return serde_json::to_string_pretty(self)
                .map(|s| s + "\n")
                .map_err(|e| error(format!("cannot serialize report: {e}")));
        }
        let mut text = format!(
            "{}  modules {}  ports {}\n",
            self.top,
            self.modules.len(),
            self.interface.ports.len()
        );
        for port in &self.interface.ports {
            if port.role != Role::Data {
                write!(text, "  {}  {}", port.name, port.role.label()).unwrap();
                if let Some(domain) = &port.domain {
                    write!(text, "  domain {domain}").unwrap();
                }
                text.push('\n');
            }
        }
        if let Some(synthesis) = &self.synthesis {
            synthesis.describe(&mut text)?;
            text.push_str("Physical timing unavailable without place and route.\n");
        } else {
            text.push_str("Synthesis and timing unavailable for an RTL-only build.\n");
        }
        Ok(text)
    }
}
