pub mod actual_formal;

pub use actual_formal::{ActualFormalBinder, FormalBinding};

pub(crate) fn invalid_disconnect(
    callable: &str,
    port: &syl_hir::HirSignatureParam,
    actual: syl_span::Span,
    reason: impl Into<String>,
) -> crate::CompileError {
    crate::CompileError::lowering_with_related(
        crate::CapabilityError::InvalidDisconnect {
            callable: callable.to_owned(),
            name: port.name.clone(),
            reason: reason.into(),
        },
        actual,
        [(port.span, format!("port {} declared here", port.name))],
    )
}
