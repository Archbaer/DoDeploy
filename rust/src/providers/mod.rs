use crate::ir::{ProjectIR, Recommendation, RenderResult};

pub mod aws;
pub mod azure;
mod connection_diagnostics;
pub(crate) mod connection_options;
pub(crate) mod connections;
pub mod gcp;
mod limitations;
pub(crate) mod references;
pub(crate) mod runtime;
pub mod shared;

pub fn recommendations(provider: crate::ir::ProviderId, ir: &ProjectIR) -> Vec<Recommendation> {
    match provider {
        crate::ir::ProviderId::Aws => aws::recommendations(ir),
        crate::ir::ProviderId::Gcp => gcp::recommendations(ir),
        crate::ir::ProviderId::Azure => azure::recommendations(ir),
    }
}

pub fn render(provider: crate::ir::ProviderId, ir: &ProjectIR) -> RenderResult {
    let mut protected = ir.clone();
    let diagnostics =
        crate::secret_detection::protect(&mut protected, crate::ir::DiagnosticStage::Render);
    if !diagnostics.is_empty() {
        return RenderResult {
            files: Default::default(),
            diagnostics,
        };
    }
    let ir = &protected;
    let mount_errors = crate::secret_mounts::validate(ir);
    if !mount_errors.is_empty() {
        return RenderResult {
            files: Default::default(),
            diagnostics: mount_errors
                .into_iter()
                .map(|message| {
                    crate::ir::Diagnostic::error(crate::ir::DiagnosticStage::Spec, message)
                })
                .collect(),
        };
    }
    let validation_errors = crate::validation::errors(provider, ir);
    if !validation_errors.is_empty() {
        return RenderResult {
            files: Default::default(),
            diagnostics: validation_errors,
        };
    }
    let mut result = match provider {
        crate::ir::ProviderId::Aws => aws::render(ir),
        crate::ir::ProviderId::Gcp => gcp::render(ir),
        crate::ir::ProviderId::Azure => azure::render(ir),
    };
    result
        .diagnostics
        .extend(crate::secret_mounts::fallback_diagnostics(provider, ir));
    connection_diagnostics::add(provider, ir, &mut result);
    result
}
