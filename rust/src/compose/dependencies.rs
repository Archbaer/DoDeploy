use super::*;

fn list(value: &Value, path: &[String], issues: &mut Vec<Issue>) -> Vec<String> {
    let Some(items) = value.as_sequence() else {
        issues.push(Issue::new(path, "expected an array of service names"));
        return Vec::new();
    };
    let mut result = Vec::new();
    for item in items {
        match item.as_str() {
            Some(text) if !text.trim().is_empty() => result.push(text.to_string()),
            _ => issues.push(Issue::new(path, "expected a nonempty service name")),
        }
    }
    result
}

pub(super) fn external(root: &Value, issues: &mut Vec<Issue>) -> Vec<String> {
    let mut result: IndexSet<String> = IndexSet::new();
    if let Some(value) = root.get("x-dodeploy-external-services") {
        result.extend(list(
            value,
            &["x-dodeploy-external-services".to_string()],
            issues,
        ));
    }
    if let Some(services) = root.get("services").and_then(Value::as_mapping) {
        for (name, service) in services {
            if service
                .get("profiles")
                .and_then(Value::as_sequence)
                .is_some_and(|p| !p.is_empty())
            {
                continue;
            }
            if let Some(links) = service.get("external_links") {
                let path = vec![
                    "services".to_string(),
                    key_to_string(name).unwrap_or_default(),
                    "external_links".to_string(),
                ];
                for link in list(links, &path, issues) {
                    let (source, alias) = link.split_once(':').unwrap_or((&link, ""));
                    for candidate in [source, alias] {
                        if !candidate.is_empty() && !services.contains_key(candidate) {
                            result.insert(candidate.to_string());
                        }
                    }
                }
            }
        }
    }
    result.into_iter().collect()
}

pub(super) fn check(compose: &ComposeFile) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let active: IndexSet<&str> = compose
        .services
        .iter()
        .filter(|(_, service)| service.profiles.is_empty())
        .map(|(name, _)| name.as_str())
        .collect();
    let mut graph = IndexMap::new();
    for (name, service) in &compose.services {
        if !service.profiles.is_empty() {
            continue;
        }
        for dep in &service.depends_on {
            if active.contains(dep.as_str()) || compose.external_services.contains(dep) {
                continue;
            }
            let profiled = compose.services.iter().any(|(other, _)| other == dep);
            let reason = if profiled {
                "which is disabled by its profiles"
            } else {
                "which is not declared"
            };
            diagnostics.push(Diagnostic::error(
                DiagnosticStage::Normalize,
                format!(
                    "service {}: depends_on refers to {}, {}; add the service or declare an external service in x-dodeploy-external-services",
                    crate::validation::q(name),
                    crate::validation::q(dep),
                    reason
                ),
            ));
        }
        graph.insert(name.clone(), service.depends_on.clone());
    }
    for cycle in crate::validation::cycles(&graph) {
        diagnostics.push(Diagnostic::error(
            DiagnosticStage::Normalize,
            crate::validation::cycle_message(&cycle),
        ));
    }
    diagnostics
}
