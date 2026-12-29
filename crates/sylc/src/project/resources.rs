//! Shared bridge between project resource resolution and native elaboration.
use super::{Analysis, missing_graph};
use crate::{instance, sim};
use std::sync::Arc;
use syl_session::instance::{ResourceSource, image_diagnostic};
use syl_sim::{SimDesign, SimLoadError};
use syl_span::{Diagnostic, Span};

impl Analysis<'_> {
    pub(crate) fn read_image(&self, declared: &str) -> Result<Arc<str>, String> {
        self.resources.read(declared)
    }

    pub(crate) fn load_error(&self, error: SimLoadError) -> Box<Diagnostic> {
        match error {
            SimLoadError::Image {
                declared,
                span,
                message,
            } => self.image_error(&declared, span, message, "E_SIM"),
            other => sim::design_error(other.into()),
        }
    }

    pub(crate) fn image_error(
        &self,
        declared: &str,
        span: Span,
        message: String,
        fallback_code: &str,
    ) -> Box<Diagnostic> {
        let path = self.resources.path(declared);
        // Read failures already identify the resolved path. Parse
        // errors only carry a memory name, image line and explanation.
        let message = if message.contains(path.to_string_lossy().as_ref()) {
            message
        } else {
            format!("memory image {declared:?} at {}: {message}", path.display())
        };
        let diagnostic = image_diagnostic(&self.snapshot, span, message);
        if self.resources.source(declared) == ResourceSource::Declaration {
            Box::new(diagnostic.with_code(fallback_code).with_source("sylc"))
        } else {
            Box::new(diagnostic)
        }
    }

    pub(crate) fn validate_resources(&self, design: &SimDesign) -> Result<(), Box<Diagnostic>> {
        if self.resources.override_paths().next().is_none() {
            return Ok(());
        }
        let top = design
            .instances
            .first()
            .and_then(|instance| design.instance_families().get(instance.template.0))
            .ok_or_else(missing_graph)?
            .module
            .join(".");
        let selected = self
            .snapshot
            .hwir()
            .ok_or_else(missing_graph)?
            .select_top_including_extern(&top)
            .map_err(|e| crate::cli_error("E_CLI", e.to_string()))?;
        self.resources
            .validate(&selected)
            .map_err(instance::diagnostic)
    }
}
