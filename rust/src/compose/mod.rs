use crate::ir::{
    ComputeKind, ComputeUnit, Datastore, DatastoreContract, DatastoreEngine, Diagnostic,
    DiagnosticStage, Healthcheck, Meta, NetworkIR, Port, ProjectIR, Protocol, Source, StorageKind,
    StorageNode,
};
use std::net::Ipv6Addr;

use indexmap::{IndexMap, IndexSet};
use yaml_serde::{Mapping, Number, Value};

const MIN_STRING: &str = "Too small: expected string to have >=1 characters";
const MIN_ONE: &str = "Too small: expected number to be >=1";
const MAX_PORT: &str = "Too big: expected number to be <=65535";
const POSITIVE: &str = "Too small: expected number to be >0";
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const MIN_SAFE_INTEGER: f64 = -9_007_199_254_740_991.0;
const SAFE_INTEGER_TOO_BIG: &str = "Too big: expected int to be <=9007199254740991";
const SAFE_INTEGER_TOO_SMALL: &str = "Too small: expected int to be >=-9007199254740991";
const MAX_U32: f64 = 4_294_967_295.0;

pub(crate) use inputs::valid_secret_path;

pub struct Normalized {
    pub ir: ProjectIR,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn normalize_source(content: &str) -> Result<Normalized, Vec<Diagnostic>> {
    normalize_with_base(content, None)
}

/// Normalize Compose content and resolve relative inputs beside the Compose file.
pub fn normalize_source_at(
    path: &std::path::Path,
    content: &str,
) -> Result<Normalized, Vec<Diagnostic>> {
    let base = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    normalize_with_base(content, Some(base))
}

fn normalize_with_base(
    content: &str,
    base: Option<&std::path::Path>,
) -> Result<Normalized, Vec<Diagnostic>> {
    let mut document: Value = yaml_serde::from_str(content)
        .map_err(|error| vec![parse_error(format!("invalid YAML: {error}"))])?;
    document
        .apply_merge()
        .map_err(|error| vec![parse_error(format!("invalid YAML: {error}"))])?;

    let mut issues = Vec::new();
    let mut compose = validate_compose(&document, &mut issues);
    if !issues.is_empty() {
        return Err(vec![parse_error(format!(
            "not a valid compose file — {}",
            format_issues(&issues)
        ))]);
    }

    let mut input_diagnostics = Vec::new();
    inputs::load_env_files(&mut compose, base, &mut input_diagnostics)?;
    inputs::prepare_secrets(&mut compose, &mut input_diagnostics)?;

    let (ir, mut diagnostics) = normalize_compose(compose);
    input_diagnostics.append(&mut diagnostics);
    diagnostics = input_diagnostics;
    match ir {
        Some(mut ir) => {
            let errors = crate::secret_detection::protect(&mut ir, DiagnosticStage::Normalize);
            if !errors.is_empty() {
                diagnostics.extend(errors);
                return Err(diagnostics);
            }
            Ok(Normalized { ir, diagnostics })
        }
        None => Err(diagnostics),
    }
}

mod build;
mod compat;
mod inputs;
mod normalize;
mod schema;
mod validate;

use build::*;
use compat::*;
use normalize::*;
use schema::*;
use validate::*;

#[cfg(test)]
mod tests;
