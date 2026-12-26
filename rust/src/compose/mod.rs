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

    let needed = interpolate::needs_interpolation(&document);
    let mut interpolator = interpolate::Interpolator::new(base, needed)?;
    interpolator.document(&mut document);
    if !interpolator.errors.is_empty() {
        return Err(interpolator.errors);
    }

    let mut issues = Vec::new();
    let mut compose = validate_compose(&document, &mut issues);
    if !issues.is_empty() {
        return Err(vec![parse_error(format!(
            "not a valid compose file — {}",
            format_issues(&issues)
        ))]);
    }

    let mut input_diagnostics = Vec::new();
    inputs::load_env_files(
        &mut compose,
        base,
        &mut interpolator,
        &mut input_diagnostics,
    )?;
    let mut interpolation_diagnostics = std::mem::take(&mut interpolator.diagnostics);
    interpolation_diagnostics.append(&mut input_diagnostics);
    let mut input_diagnostics = interpolation_diagnostics;
    inputs::prepare_secrets(&mut compose, &mut input_diagnostics)?;
    aliases::resolve(&mut compose, &mut input_diagnostics);

    let mut dependency_errors = dependencies::check(&compose);
    let mut check_diagnostics = Vec::new();
    checks::check(&compose, &mut check_diagnostics);
    check_diagnostics.extend(checks::additional_values(&document));
    for diagnostic in check_diagnostics {
        if diagnostic.severity == crate::ir::DiagnosticSeverity::Error {
            dependency_errors.push(diagnostic);
        } else {
            input_diagnostics.push(diagnostic);
        }
    }
    input_diagnostics.extend(checks::unsupported_fields(&document));
    checks::remove_unresolved(&mut compose);
    let external_services = compose.external_services.clone();
    let (ir, mut diagnostics) = normalize_compose(compose);
    input_diagnostics.append(&mut diagnostics);
    diagnostics = input_diagnostics;
    if !dependency_errors.is_empty() {
        diagnostics.extend(dependency_errors);
        return Err(diagnostics);
    }
    match ir {
        Some(mut ir) => {
            ir.external_services = external_services;
            for (service, key) in &interpolator.secret_environment {
                if let Some(unit) = ir.compute.iter_mut().find(|unit| &unit.name == service)
                    && unit.env.contains_key(key)
                    && !unit.secrets.contains(key)
                {
                    unit.secrets.push(key.clone());
                }
            }
            let errors = crate::secret_detection::protect(&mut ir, DiagnosticStage::Normalize);
            diagnostics.extend(errors);
            if diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == crate::ir::DiagnosticSeverity::Error)
            {
                return Err(diagnostics);
            }
            Ok(Normalized { ir, diagnostics })
        }
        None => Err(diagnostics),
    }
}

mod aliases;
mod build;
mod checks;
mod compat;
mod dependencies;
mod inputs;
mod interpolate;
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
