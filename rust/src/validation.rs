use indexmap::{IndexMap, IndexSet};

use crate::ir::{Diagnostic, DiagnosticStage, ProjectIR, ProviderId};

pub(crate) fn q(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(crate) fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub(crate) fn unresolved_interpolation(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.iter().enumerate().any(|(i, b)| {
        *b == b'$'
            && bytes
                .get(i + 1)
                .is_some_and(|next| *next == b'{' || *next == b'_' || next.is_ascii_alphabetic())
    })
}

pub(crate) fn valid_image_digest(image: &str) -> bool {
    let Some((name, digest)) = image.split_once('@') else {
        return true;
    };
    if name.is_empty() {
        return false;
    }
    let Some((algorithm, encoded)) = digest.split_once(':') else {
        return unresolved_interpolation(digest);
    };
    let expected = match algorithm {
        "sha256" => 64,
        "sha384" => 96,
        "sha512" => 128,
        _ => return unresolved_interpolation(algorithm),
    };
    if unresolved_interpolation(encoded) {
        return !encoded.contains('@');
    }
    encoded.len() == expected
        && encoded
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn valid_region(provider: ProviderId, region: &str) -> bool {
    let lower_letters = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase());
    match provider {
        ProviderId::Aws => {
            let parts: Vec<&str> = region.split('-').collect();
            if !(3..=4).contains(&parts.len()) {
                return false;
            }
            let last = parts[parts.len() - 1];
            !last.is_empty()
                && last.bytes().all(|b| b.is_ascii_digit())
                && parts[..parts.len() - 1].iter().all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                })
                && lower_letters(parts[0])
        }
        ProviderId::Gcp => {
            let Some((area, rest)) = region.split_once('-') else {
                return false;
            };
            let digits = rest.bytes().rev().take_while(u8::is_ascii_digit).count();
            lower_letters(area)
                && digits > 0
                && digits < rest.len()
                && lower_letters(&rest[..rest.len() - digits])
        }
        ProviderId::Azure => {
            if region.is_empty() {
                return false;
            }
            // Azure accepts both programmatic names (eastus) and display names (East US).
            region
                .split(' ')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
                && region.as_bytes()[0].is_ascii_alphabetic()
        }
    }
}

pub(crate) fn region_error(provider: ProviderId) -> String {
    let example = match provider {
        ProviderId::Aws => "us-east-1",
        ProviderId::Gcp => "us-central1",
        ProviderId::Azure => "eastus",
    };
    format!(
        "meta.region: invalid region for {}; expected a region such as {example}",
        provider.as_str()
    )
}

/// Find cycles in a directed graph. Each returned cycle repeats its first node at the end.
pub(crate) fn cycles(graph: &IndexMap<String, Vec<String>>) -> Vec<Vec<String>> {
    // Iterative depth-first search avoids overflowing the stack on long dependency chains.
    let mut state: IndexMap<&str, u8> = IndexMap::new();
    let mut result = Vec::new();
    for root in graph.keys() {
        if state.contains_key(root.as_str()) {
            continue;
        }
        let mut stack: Vec<(&str, usize)> = vec![(root.as_str(), 0)];
        state.insert(root.as_str(), 1);
        while let Some(&(node, index)) = stack.last() {
            let next = graph.get(node).and_then(|deps| deps.get(index));
            let Some(next) = next else {
                state.insert(node, 2);
                stack.pop();
                continue;
            };
            stack.last_mut().unwrap().1 += 1;
            if !graph.contains_key(next) {
                continue;
            }
            match state.get(next.as_str()).copied() {
                Some(1) => {
                    let start = stack.iter().position(|(n, _)| *n == next).unwrap_or(0);
                    let mut cycle: Vec<String> =
                        stack[start..].iter().map(|(n, _)| n.to_string()).collect();
                    cycle.push(next.clone());
                    result.push(cycle);
                }
                Some(_) => {}
                None => {
                    state.insert(next.as_str(), 1);
                    stack.push((next.as_str(), 0));
                }
            }
        }
    }
    result
}

pub(crate) fn cycle_message(cycle: &[String]) -> String {
    format!(
        "startup dependency cycle: {}; remove a dependency to make startup order acyclic",
        cycle.join(" -> ")
    )
}

pub(crate) fn errors(provider: ProviderId, ir: &ProjectIR) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    let mut error = |message: String| {
        errors.push(Diagnostic::error(DiagnosticStage::Spec, message));
    };

    if !ir.meta.region.is_empty() && !valid_region(provider, &ir.meta.region) {
        error(region_error(provider));
    }

    let mut known: IndexSet<&str> = IndexSet::new();
    known.extend(ir.compute.iter().map(|u| u.name.as_str()));
    known.extend(ir.datastores.iter().map(|d| d.name.as_str()));
    known.extend(ir.storage.iter().map(|s| s.name.as_str()));

    let mut external = IndexSet::new();
    for (index, name) in ir.external_services.iter().enumerate() {
        if name.trim().is_empty() {
            error(format!("externalServices.{index}: must not be empty"));
        } else if known.contains(name.as_str()) {
            error(format!(
                "externalServices.{index}: {} is also declared as a service in this project",
                q(name)
            ));
        } else if !external.insert(name.as_str()) {
            error(format!(
                "externalServices.{index}: duplicate external service {}",
                q(name)
            ));
        }
    }
    let exists = |name: &str| known.contains(name) || external.contains(name);

    for (index, unit) in ir.compute.iter().enumerate() {
        for (dep_index, dep) in unit.depends_on.iter().enumerate() {
            if !exists(dep) {
                error(format!(
                    "compute.{index}.dependsOn.{dep_index}: service {} depends on missing service {}; add the service or declare it as external",
                    q(&unit.name),
                    q(dep)
                ));
            }
        }
        for key in unit.env.keys().chain(unit.secrets.iter()) {
            if !valid_env_name(key) {
                let message = format!(
                    "compute.{index}.env: invalid environment variable name {}; use letters, digits, underscores, dots, or hyphens",
                    q(key)
                );
                error(message);
            }
        }
        if let Some(image) = &unit.image
            && !valid_image_digest(image)
        {
            error(format!(
                "compute.{index}.image: invalid image digest; expected sha256 with 64 hexadecimal characters, sha384 with 96, or sha512 with 128"
            ));
        }
    }
    for (index, rule) in ir.network.security_group_rules.iter().enumerate() {
        for (field, endpoint) in [("from", &rule.from), ("to", &rule.to)] {
            if !endpoint.is_empty() && !exists(endpoint) {
                error(format!(
                    "network.securityGroupRules.{index}.{field}: unknown service {}; add the service or declare it as external",
                    q(endpoint)
                ));
            }
        }
    }
    for (index, node) in ir.storage.iter().enumerate() {
        for (shared_index, name) in node.shared_by.iter().enumerate() {
            if !exists(name) {
                error(format!(
                    "storage.{index}.sharedBy.{shared_index}: unknown service {}",
                    q(name)
                ));
            }
        }
    }

    let mut seen = IndexSet::new();
    errors.retain(|d| seen.insert(d.message.clone()));
    errors
}

/// Specs do not distinguish explicit startup dependencies from runtime URL
/// references added during Compose normalization. Ignore edges supported by
/// runtime connections when warning about cycles in a spec.
pub(crate) fn spec_cycle_warnings(ir: &ProjectIR) -> Vec<Diagnostic> {
    let names: Vec<String> = ir
        .compute
        .iter()
        .map(|u| u.name.clone())
        .chain(ir.datastores.iter().map(|d| d.name.clone()))
        .collect();
    let graph = ir
        .compute
        .iter()
        .map(|unit| {
            let mut runtime: IndexSet<String> = crate::topology::service_refs(&unit.env, &names)
                .into_iter()
                .map(|r| r.service)
                .collect();
            for (key, value) in &unit.env {
                if crate::providers::connections::host_prefix(key).is_some() {
                    runtime.insert(value.trim().to_string());
                }
            }
            let deps = unit
                .depends_on
                .iter()
                .filter(|dep| !runtime.contains(*dep))
                .cloned()
                .collect();
            (unit.name.clone(), deps)
        })
        .collect();
    cycles(&graph)
        .iter()
        .map(|cycle| Diagnostic::warning(DiagnosticStage::Spec, cycle_message(cycle)))
        .collect()
}
