//! Portable records of a selected hardware top. An imported record is a claim
//! about a snapshot. Verify it against the caller's inputs before using it.
//! Paths in a record never instruct the session to open a project.
mod inputs;
mod json;
pub mod parameters;
mod resources;
mod selection;

pub use inputs::{InputKind, InstanceInput, source_digest};
pub use resources::{InstanceResource, ResourceInputs, ResourceSource, image_diagnostic};

use crate::{AnalysisSnapshot, ProjectManifest, manifest::sha256};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};
use syl_elab::specialization::{Bindings, ParamValue};
use syl_span::Diagnostic;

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

/// Check a concrete top against an immutable snapshot. Returns effective
/// bindings and physical port widths in bits. Source and resource pins are
/// outside this query. Use [Instance::resolve] to record a portable design.
pub fn specialize(
    snapshot: &AnalysisSnapshot,
    top: &str,
    overrides: &Bindings,
) -> Result<(Bindings, BTreeMap<String, u64>)> {
    let (output, selection) = selection::select(snapshot, top)?;
    selection::bind(output, selection.top(), overrides)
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
    #[serde(with = "parameters")]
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
        Self::resolve_with_resources(
            snapshot,
            top,
            overrides,
            mode,
            &ResourceInputs::new(manifest),
        )
    }

    /// Resolve using caller-selected images. Use the same inputs when staging
    /// or simulating the resolved instance to consume the exact verified bytes.
    pub fn resolve_with_resources(
        snapshot: &AnalysisSnapshot,
        top: &str,
        overrides: &Bindings,
        mode: InstanceMode,
        resources: &ResourceInputs,
    ) -> Result<Self> {
        let (output, selection) = selection::select(snapshot, top)?;
        let module = selection.top();
        let (parameters, port_widths) = match mode {
            InstanceMode::Concrete => selection::bind(output, module, overrides)?,
            InstanceMode::Template if overrides.is_empty() => (Bindings::new(), BTreeMap::new()),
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
            inputs: inputs::collect(snapshot, resources.manifest)?,
            resources: resources.collect(snapshot, &selection)?,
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
        self.verified_with_resources(snapshot, &ResourceInputs::new(manifest))
    }

    /// Verify with caller-selected images. The saved description cannot add
    /// paths to the set of files that the caller authorized for reading.
    pub fn verified_with_resources(
        &self,
        snapshot: &AnalysisSnapshot,
        resources: &ResourceInputs,
    ) -> Result<Self> {
        self.compare(snapshot, resources, SourceComparison::Exact)
    }

    /// Resolve a comparison run against edited project sources. This allows
    /// only [InputKind::Source] content digests to differ from [Self::verified].
    /// A comparison cannot establish that a saved failure was reproduced.
    pub fn compare_sources(
        &self,
        snapshot: &AnalysisSnapshot,
        manifest: Option<&ProjectManifest>,
    ) -> Result<Self> {
        self.compare_sources_with_resources(snapshot, &ResourceInputs::new(manifest))
    }

    /// Like [Self::compare_sources], preserving all caller-selected image pins.
    pub fn compare_sources_with_resources(
        &self,
        snapshot: &AnalysisSnapshot,
        resources: &ResourceInputs,
    ) -> Result<Self> {
        self.compare(snapshot, resources, SourceComparison::AllowEdits)
    }

    fn compare(
        &self,
        snapshot: &AnalysisSnapshot,
        resources: &ResourceInputs,
        source: SourceComparison,
    ) -> Result<Self> {
        let mut expected = Cow::Borrowed(self);
        if resources.manifest.is_none()
            && let Some(moved) = inputs::relocate(self, snapshot)
        {
            expected = Cow::Owned(moved);
        }
        let current = Self::resolve_with_resources(
            snapshot,
            expected.top(),
            &self.overrides(),
            self.mode(),
            resources,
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
        if expected.inputs() == current.inputs() && expected.resources() != current.resources() {
            return Err(resources.difference(
                snapshot,
                expected.top(),
                expected.resources(),
                current.resources(),
            ));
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

#[cfg(test)]
mod resource_tests;
