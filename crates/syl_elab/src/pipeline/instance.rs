use super::ElaborationOutput;
use crate::{driver::drc, specialization};
use syl_span::{Diagnostic, Span};

impl ElaborationOutput {
    /// Validate guarded projections for a concrete entry and its reachable placements.
    ///
    /// Pass the emitted module name and any explicit parameter overrides. The same
    /// declaration-order defaults and type checks as [specialization::bindings]
    /// apply. A partial or cancelled elaboration cannot certify a specialization.
    pub fn check_instance(
        &self,
        module: &str,
        parameters: &specialization::Bindings,
    ) -> Result<(), Box<Diagnostic>> {
        let invalid = |message: String| {
            Box::new(Diagnostic::new(Span::default(), message).with_source("syl_elab"))
        };
        let (Some(hwir), Some(eir), Some(facts)) = (self.hwir(), self.eir(), self.driver_facts())
        else {
            return Err(self
                .diagnostics()
                .first()
                .cloned()
                .map(Box::new)
                .unwrap_or_else(|| {
                    invalid("instance validation requires a complete elaboration".into())
                }));
        };
        let entry = hwir
            .modules()
            .iter()
            .find(|candidate| candidate.name() == module)
            .ok_or_else(|| invalid(format!("unknown entry module {module}")))?;
        let resolved = specialization::bindings(entry, parameters).map_err(invalid)?;
        drc::check_instance(&eir.design, &facts.facts, module, &resolved)
            .map_err(|error| Box::new(error.into()))
    }
}
