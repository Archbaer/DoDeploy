use crate::ir::{ProjectIR, Recommendation, RenderResult};

pub mod aws;
pub mod azure;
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
    match provider {
        crate::ir::ProviderId::Aws => aws::render(ir),
        crate::ir::ProviderId::Gcp => gcp::render(ir),
        crate::ir::ProviderId::Azure => azure::render(ir),
    }
}
