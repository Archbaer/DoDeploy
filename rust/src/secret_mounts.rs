use crate::ir::{ComputeKind, ComputeTarget, Diagnostic, DiagnosticStage, ProjectIR, ProviderId};

/// Environment variable used when a runtime cannot mount a Compose secret file.
pub(crate) fn environment_name(unit: &crate::ir::ComputeUnit, index: usize) -> String {
    let mut used = indexmap::IndexSet::new();
    for key in unit.env.keys().chain(unit.secrets.iter()) {
        used.insert(key.clone());
        if let Some(value) = unit.env.get(key)
            && let Some(base) = crate::topology::secret_file_base(key, value)
        {
            used.insert(base.to_string());
        }
    }
    let mut result = String::new();
    for mount in unit.secret_mounts.iter().take(index + 1) {
        let mut base = String::new();
        for c in mount.source.chars() {
            if c.is_ascii_alphanumeric() {
                base.push(c.to_ascii_uppercase());
            } else if !base.ends_with('_') {
                base.push('_');
            }
        }
        base = base.trim_matches('_').to_string();
        if base.is_empty() {
            base = "SECRET".to_string();
        }
        if base.as_bytes()[0].is_ascii_digit() {
            base.insert(0, '_');
        }
        result = base.clone();
        let mut suffix = 2;
        while !used.insert(result.clone()) {
            result = format!("{base}_{suffix}");
            suffix += 1;
        }
    }
    result
}

pub(crate) fn validate(ir: &ProjectIR) -> Vec<String> {
    let mut errors = Vec::new();
    for (i, unit) in ir.compute.iter().enumerate() {
        let mut targets = indexmap::IndexSet::new();
        for (j, mount) in unit.secret_mounts.iter().enumerate() {
            let path = format!("compute.{i}.secretMounts.{j}");
            if mount.source.is_empty() {
                errors.push(format!("{path}.source: must not be empty"));
            }
            if !crate::compose::valid_secret_path(&mount.target) || !mount.target[1..].contains('/')
            {
                errors.push(format!(
                    "{path}.target: must be an absolute file path without traversal or control characters"
                ));
            } else if !targets.insert(mount.target.as_str()) {
                errors.push(format!("{path}.target: duplicate secret mount target"));
            } else if unit.env.iter().any(|(key, value)| {
                crate::topology::secret_file_base(key, value).is_some()
                    && value.trim() == mount.target
            }) {
                errors.push(format!(
                    "{path}.target: an environment file secret already uses this target"
                ));
            }
        }
    }
    errors
}

pub(crate) fn fallback_diagnostics(provider: ProviderId, ir: &ProjectIR) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for unit in &ir.compute {
        for (index, mount) in unit.secret_mounts.iter().enumerate() {
            let service = serde_json::to_string(&unit.name).unwrap_or_default();
            let source = serde_json::to_string(&mount.source).unwrap_or_default();
            let target = serde_json::to_string(&mount.target).unwrap_or_default();
            if unit.kind == ComputeKind::Stateful {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Render,
                    format!(
                        "service {service}: secret {source} for {target} requires manual delivery to this stateful workload"
                    ),
                ));
            } else if provider == ProviderId::Aws {
                let env = environment_name(unit, index);
                if matches!(
                    unit.target,
                    Some(ComputeTarget::Ec2 | ComputeTarget::Apprunner)
                ) {
                    diagnostics.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Render,
                        format!(
                            "service {service}: secret {source} requires manual delivery at {target} on EC2 or App Runner"
                        ),
                    ));
                } else {
                    diagnostics.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Render,
                        format!(
                            "service {service}: Compose secret {source} is injected as secret environment variable {env}; update the application to read this variable or write it to {target}"
                        ),
                    ));
                }
            }
        }
    }
    diagnostics
}
