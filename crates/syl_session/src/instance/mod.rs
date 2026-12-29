//! Portable records of a selected hardware top. An imported record is a claim
//! about a snapshot. Verify it against the caller's inputs before using it.
//! Paths in a record never instruct the session to open a project.
mod inputs;
pub(crate) mod json;
mod resources;

pub use inputs::{InputKind, InstanceInput, source_digest};
pub use resources::{InstanceResource, ResourceSource};

use crate::{AnalysisSnapshot, CancellationToken, ProjectManifest, manifest::sha256};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};
use syl_elab::specialization::{self, Bindings, ParamValue};
use syl_span::{Diagnostic, DiagnosticSeverity};

/// Version of the instance description shared by tooling and saved test cases.
pub const SCHEMA_VERSION: u32 = 1;

/// A template leaves parameters open. A concrete design uses all source defaults
/// that were not explicitly overridden and has known top-level port widths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceMode {
    Template,
    Concrete,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InstanceError {
    /// Invalid request, selection, or static parameter expression.
    #[error("{0}")]
    Invalid(String),
    /// A saved instance no longer describes this project.
    #[error("instance mismatch: {0}")]
    Mismatch(String),
    /// A design error with its original source location and related spans.
    #[error("{0}")]
    Diagnostic(Box<Diagnostic>),
}

type Result<T> = std::result::Result<T, InstanceError>;

enum SourceComparison {
    Exact,
    AllowEdits,
}

impl From<String> for InstanceError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}

fn unavailable(snapshot: &AnalysisSnapshot) -> InstanceError {
    let error = |d: &&Diagnostic| d.severity == DiagnosticSeverity::Error;
    let diagnostic = snapshot
        .diagnostics()
        .iter()
        .find(error)
        .cloned()
        .or_else(|| snapshot.semantic_diagnostics().iter().find(error).cloned());
    match diagnostic {
        Some(diagnostic) => InstanceError::Diagnostic(Box::new(diagnostic)),
        None => InstanceError::Invalid("missing hardware graph".into()),
    }
}

/// Parse explicit nat and bool choices, preserving the distinction between 1 and true.
pub fn parse_parameters(args: &[String]) -> std::result::Result<Bindings, String> {
    let mut out = Bindings::new();
    for arg in args {
        let (name, raw) = arg
            .split_once('=')
            .ok_or_else(|| format!("expected --param K=V, got {arg}"))?;
        let value = match raw {
            "true" => ParamValue::Bool(true),
            "false" => ParamValue::Bool(false),
            _ => ParamValue::Nat(
                raw.parse()
                    .map_err(|_| format!("invalid parameter {arg}"))?,
            ),
        };
        if out.insert(name.to_owned(), value).is_some() {
            return Err(format!("duplicate parameter {name}"));
        }
    }
    Ok(out)
}

/// Versioned description of one design. Call [Self::verify] after deserialization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Instance(#[serde(deserialize_with = "json::record")] Description);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    #[serde(deserialize_with = "json::version")]
    schema_version: u32,
    tool_version: String,
    mode: InstanceMode,
    top: String,
    module: String,
    #[serde(
        serialize_with = "json::serialize_parameters",
        deserialize_with = "json::parameters"
    )]
    parameters: Bindings,
    defaulted: Vec<String>,
    #[serde(deserialize_with = "json::unique_map")]
    port_widths: BTreeMap<String, u64>,
    #[serde(deserialize_with = "json::records")]
    inputs: Vec<InstanceInput>,
    #[serde(deserialize_with = "json::records")]
    resources: Vec<InstanceResource>,
}

impl Instance {
    /// Select exactly one non-external top from an analyzed project. Concrete
    /// bindings use the same evaluator as simulation and hardware inspection.
    /// The manifest must account for any registered external opaque summaries.
    pub fn resolve(
        snapshot: &AnalysisSnapshot,
        manifest: Option<&ProjectManifest>,
        top: &str,
        overrides: &Bindings,
        mode: InstanceMode,
    ) -> Result<Self> {
        let output = snapshot
            .hardware_output_with_token(None, &CancellationToken::new())
            .map_err(|err| err.to_string())?
            .ok_or_else(|| unavailable(snapshot))?;
        let hwir = output.hwir().ok_or_else(|| unavailable(snapshot))?;
        let selection = hwir.select_top(top).map_err(|e| e.to_string())?;
        let module = selection.top();
        let mut port_widths = BTreeMap::new();
        let parameters = match mode {
            InstanceMode::Concrete => {
                let bindings = specialization::bindings(module, overrides)?;
                output
                    .check_instance(module.name(), &bindings)
                    .map_err(InstanceError::Diagnostic)?;
                for port in module.ports() {
                    let width =
                        specialization::dimension(port.width(), &bindings).map_err(|err| {
                            format!("invalid width for {}.{}: {err}", module.name(), port.name())
                        })?;
                    port_widths.insert(port.name().to_owned(), u64::from(width));
                }
                bindings
            }
            InstanceMode::Template if overrides.is_empty() => Bindings::new(),
            InstanceMode::Template => {
                return Err(InstanceError::Invalid(
                    "a template cannot bind concrete parameters".into(),
                ));
            }
        };
        let defaulted = parameters
            .keys()
            .filter(|name| !overrides.contains_key(*name))
            .cloned()
            .collect();
        Ok(Self(Description {
            schema_version: SCHEMA_VERSION,
            tool_version: env!("CARGO_PKG_VERSION").into(),
            mode,
            top: if module.canonical_path().is_empty() {
                module.name().into()
            } else {
                module.canonical_path().join(".")
            },
            module: module.name().into(),
            parameters,
            defaulted,
            port_widths,
            inputs: inputs::collect(snapshot, manifest)?,
            resources: resources::collect(&selection)?,
        }))
    }

    /// Recompute selection, defaults, widths and pins from trusted project inputs.
    /// Never treat effective values inherited from defaults as explicit overrides.
    pub fn verify(
        &self,
        snapshot: &AnalysisSnapshot,
        manifest: Option<&ProjectManifest>,
    ) -> Result<()> {
        self.verified(snapshot, manifest).map(|_| ())
    }

    /// Return the verified instance using the current canonical module name.
    /// A standalone source can move between directories when its basename,
    /// contents and every other input remain identical.
    pub fn verified(
        &self,
        snapshot: &AnalysisSnapshot,
        manifest: Option<&ProjectManifest>,
    ) -> Result<Self> {
        self.compare(snapshot, manifest, SourceComparison::Exact)
    }

    /// Resolve a comparison run against edited project sources. This allows
    /// only [InputKind::Source] content digests to differ from [Self::verified].
    /// A comparison cannot establish that a saved failure was reproduced.
    pub fn compare_sources(
        &self,
        snapshot: &AnalysisSnapshot,
        manifest: Option<&ProjectManifest>,
    ) -> Result<Self> {
        self.compare(snapshot, manifest, SourceComparison::AllowEdits)
    }

    fn compare(
        &self,
        snapshot: &AnalysisSnapshot,
        manifest: Option<&ProjectManifest>,
        source: SourceComparison,
    ) -> Result<Self> {
        let mut expected = Cow::Borrowed(self);
        if manifest.is_none()
            && let Some(moved) = inputs::relocate(self, snapshot)
        {
            expected = Cow::Owned(moved);
        }
        let current = Self::resolve(
            snapshot,
            manifest,
            expected.top(),
            &self.overrides(),
            self.mode(),
        )?;
        if matches!(source, SourceComparison::AllowEdits) {
            for (pin, new) in expected.to_mut().0.inputs.iter_mut().zip(current.inputs()) {
                if pin.kind == InputKind::Source && new.kind == InputKind::Source {
                    pin.sha256.clone_from(&new.sha256);
                }
            }
        }
        if *expected == current {
            return Ok(current);
        }
        Err(InstanceError::Mismatch(expected.difference(&current)))
    }

    fn difference(&self, current: &Self) -> String {
        if self.0.tool_version != current.0.tool_version {
            format!(
                "tool version {} differs from {}",
                self.0.tool_version, current.0.tool_version
            )
        } else if self.inputs() != current.inputs() {
            inputs::difference(self.inputs(), current.inputs())
        } else if self.resources() != current.resources() {
            "resource declarations changed".into()
        } else if self.top() != current.top() || self.module() != current.module() {
            "top identity changed".into()
        } else if self.parameters() != current.parameters()
            || self.defaulted() != current.defaulted()
        {
            "effective parameters or defaults changed".into()
        } else {
            "port widths changed".into()
        }
    }

    /// SHA-256 of the compact canonical JSON encoding, including all input pins.
    pub fn digest(&self) -> String {
        sha256(serde_json::to_vec(self).expect("instance fields are JSON serializable"))
    }

    /// Canonical dotted Syl name, suitable for unambiguous selection.
    pub fn top(&self) -> &str {
        &self.0.top
    }

    /// Physical name used in HWIR and the generated module.
    pub fn module(&self) -> &str {
        &self.0.module
    }

    pub fn mode(&self) -> InstanceMode {
        self.0.mode
    }

    /// All effective top parameters, including evaluated defaults.
    pub fn parameters(&self) -> &Bindings {
        &self.0.parameters
    }

    /// Names whose effective values came from source defaults.
    pub fn defaulted(&self) -> &[String] {
        &self.0.defaulted
    }

    /// Explicit choices only. Reapply these to recompute dependent defaults.
    pub fn overrides(&self) -> Bindings {
        let mut values = self.parameters().clone();
        for name in self.defaulted() {
            values.remove(name);
        }
        values
    }

    /// Concrete widths by physical port name. Empty for templates.
    pub fn port_widths(&self) -> &BTreeMap<String, u64> {
        &self.0.port_widths
    }

    pub fn inputs(&self) -> &[InstanceInput] {
        &self.0.inputs
    }

    pub fn resources(&self) -> &[InstanceResource] {
        &self.0.resources
    }
}

#[cfg(test)]
mod tests;
