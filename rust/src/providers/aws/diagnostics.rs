use super::*;

#[derive(Default)]
pub(super) struct AwsNotes {
    pub(super) diagnostics: Vec<Diagnostic>,
    pub(super) compute: Vec<String>,
    pub(super) data: Vec<String>,
    pub(super) network: Vec<String>,
}

impl AwsNotes {
    fn warn(&mut self, message: String) {
        self.diagnostics
            .push(Diagnostic::warning(DiagnosticStage::Render, message));
    }

    fn defer_compute(&mut self, message: String) {
        self.compute.push(format!(
            "# TODO(dodeploy): {}",
            message.replace(['\n', '\r'], " ")
        ));
        self.warn(message);
    }
}

pub(super) fn collect_notes(ir: &ProjectIR) -> AwsNotes {
    let mut notes = AwsNotes::default();
    let production = ir.meta.budget == Budget::Production;
    notes.diagnostics.extend(validate_database_identities(ir));

    for unit in &ir.compute {
        for conflict in secret_conflicts(unit) {
            notes
                .diagnostics
                .push(Diagnostic::error(DiagnosticStage::Render, conflict));
        }

        if needs_ecr(unit)
            && let Some(image) = &unit.image
        {
            notes.warn(format!(
                "{}: image {} is mapped to ECR repository {}; push the image to that repository before starting the service",
                quote(&unit.name),
                quote(image),
                quote(&format!("aws_ecr_repository.{}", tf_name(&unit.name)))
            ));
        }

        let runtime = matches!(
            unit.target,
            Some(ComputeTarget::Ec2 | ComputeTarget::Apprunner)
        );
        if (is_fargate_target(unit) && unit.kind != ComputeKind::Stateful) || runtime {
            for key in aws_secret_keys(ir, unit) {
                if runtime && !injectable_runtime_secret(unit, key) {
                    notes.defer_compute(format!(
                        "{}: secret {} has an unsupported environment variable name and requires manual injection; rename the variable to inject it automatically",
                        quote(&unit.name),
                        quote(key)
                    ));
                    continue;
                }
                let name = effective_secret_name(unit, key);
                if is_file_secret(unit, key)
                    && crate::providers::runtime::ec2_secret_file(unit, key).is_none()
                {
                    let reason = match unit.target {
                        Some(ComputeTarget::Ec2) => {
                            "; the EC2 file path is invalid or conflicts with another secret file"
                        }
                        Some(ComputeTarget::Apprunner) => {
                            "; App Runner does not support secret file mounts"
                        }
                        _ => {
                            "; use EC2 to mount the original file, or configure an application-specific file mount"
                        }
                    };
                    notes.defer_compute(format!(
                        "{}: file secret {} is translated to environment variable {}; confirm the application reads this variable or mount the secret file manually{reason}",
                        quote(&unit.name),
                        quote(key),
                        quote(name)
                    ));
                }
                match resolve_connection(ir, unit, key) {
                    Some(Err(reason)) => {
                        notes.defer_compute(format!(
                            "{}: {} requires a user-supplied connection secret because {}; supply the corresponding Terraform variable with the complete connection string",
                            quote(&unit.name),
                            quote(name),
                            reason
                        ));
                    }
                    Some(Ok(resolved)) => {
                        if let Ok(options) = resolved_options(unit, key, resolved.datastore) {
                            if options.upgraded_tls {
                                notes.warn(format!(
                                    "{}: {} requested a weaker TLS mode; the generated connection requires TLS",
                                    quote(&unit.name),
                                    quote(name)
                                ));
                            }
                            if options.custom_ca_path && options.verifies_certificate {
                                let source = if runtime {
                                    "the cloud provider".to_string()
                                } else {
                                    quote(&crate::providers::connection_options::ca_env_name(unit))
                                };
                                notes.defer_compute(format!(
                                    "{}: {} uses a custom CA certificate path; place the provider CA certificate from {} at that path in the container",
                                    quote(&unit.name),
                                    quote(name),
                                    source
                                ));
                            } else if options.verifies_certificate
                                && (runtime
                                    || resolved.datastore.engine != DatastoreEngine::Postgres)
                            {
                                notes.defer_compute(format!(
                                    "{}: {} verifies the database certificate; configure the client to use the CA certificate at {}",
                                    quote(&unit.name),
                                    quote(name),
                                    crate::providers::connection_options::CA_PATH
                                ));
                            }
                        }
                    }
                    None => {}
                }
            }
        } else {
            for (key, value) in &unit.env {
                if !unit.secrets.contains(key)
                    && !is_file_secret(unit, key)
                    && has_managed_datastore_url(ir, value)
                {
                    notes.defer_compute(format!(
                        "{}: datastore connection {} is omitted; provision an authenticated connection manually on this runtime",
                        quote(&unit.name),
                        quote(key)
                    ));
                }
            }
        }

        for warning in split_credential_warnings(ir, unit) {
            notes.defer_compute(warning);
        }

        if production {
            if unit.target == Some(ComputeTarget::Ec2) {
                let public = unit.ports.iter().any(|port| port.public);
                if public {
                    notes.diagnostics.push(Diagnostic::error(
                        DiagnosticStage::Render,
                        format!(
                            "{}: production EC2 deployment cannot expose public ports directly; use Fargate with HTTPS or remove the public ports",
                            quote(&unit.name)
                        ),
                    ));
                }
            }
            if is_fargate_target(unit) && unit.kind == ComputeKind::Cron {
                notes.warn(format!(
                    "{}: cron service runs one task to avoid duplicate scheduled jobs",
                    quote(&unit.name)
                ));
            }
        }
    }

    let specs = secret_specs(ir);
    for spec in &specs {
        if let Some(var_name) = &spec.var_name {
            let unit = &ir.compute[spec.unit_idx];
            let original = secret_var_name(&unit.name, &spec.env_name);
            if *var_name != original {
                notes.warn(format!(
                    "{}: secret {} uses Terraform variable {} because {} is already used by another input",
                    quote(&unit.name),
                    quote(&spec.env_name),
                    quote(var_name),
                    quote(&original)
                ));
            }
        }
    }

    for message in egress_diagnostics(ir) {
        notes.network.push(format!(
            "# TODO(dodeploy): {}",
            message.replace(['\n', '\r'], " ")
        ));
        notes.warn(message);
    }
    for warning in standalone_port_warnings(ir) {
        notes.defer_compute(warning);
    }
    notes.diagnostics.extend(remaining_reference_warnings(ir));

    if production {
        if !public_routes(ir).is_empty() {
            notes.network.push(
                "# TODO(dodeploy): provide an ACM certificate ARN in var.certificate_arn; production requires HTTPS".to_string(),
            );
        }
        if has_monitoring(ir) {
            notes.compute.push(
                "# TODO(dodeploy): set var.alarm_email and confirm the SNS email subscription to receive production alerts".to_string(),
            );
        }
        notes.network.push(
            "# TODO(dodeploy): initialize the S3 backend with state locking (use_lockfile on Terraform >= 1.10, or dynamodb_table on Terraform 1.9)".to_string(),
        );
        for datastore in &ir.datastores {
            if datastore.engine != DatastoreEngine::Redis {
                notes.data.push(format!(
                    "# TODO(dodeploy): initialize the schema and transfer required settings for datastore {}; run database migrations and restore any existing data before starting application services",
                    json_string(&datastore.name)
                ));
            }
        }
        if !ec2_unit_indices(ir).is_empty() {
            notes.compute.push(
                "# TODO(dodeploy): production EC2 runs on a single instance; move the services to Fargate or add redundant instances".to_string(),
            );
        }
    }
    notes
}

/// Emit only the naming locals referenced by the generated configuration.
pub(super) fn add_naming_locals(ir: &ProjectIR, files: &mut IndexMap<String, String>) {
    let mut budgets: Vec<usize> = Vec::new();
    let mut used = false;
    for content in files.values() {
        let mut rest = content.as_str();
        while let Some(index) = rest.find("local.dodeploy_project") {
            used = true;
            rest = &rest[index + "local.dodeploy_project".len()..];
            if let Some(suffix) = rest.strip_prefix("_prefix[") {
                let suffix = suffix.trim_start_matches(['\\', '"']);
                let digits: String = suffix.chars().take_while(char::is_ascii_digit).collect();
                if let Ok(value) = digits.parse::<usize>()
                    && !budgets.contains(&value)
                {
                    budgets.push(value);
                }
            }
        }
    }
    if !used {
        return;
    }
    budgets.sort_unstable();
    let mut locals = format!(
        r#"
locals {{
  # Normalize project_name in the same way as the generator.
  dodeploy_project_clean = trim(replace(lower(var.project_name), "/[^a-z0-9]+/", "-"), "-")

  dodeploy_project = var.project_name == {} ? {} : (
    local.dodeploy_project_clean == "" ? "app" : (
      can(regex("^[0-9]", local.dodeploy_project_clean)) ? "x-${{local.dodeploy_project_clean}}" : local.dodeploy_project_clean
    )
  )
"#,
        quote(&ir.meta.name),
        quote(&tf_name(&ir.meta.name))
    );
    if !budgets.is_empty() {
        locals.push_str("\n  dodeploy_project_prefix = {\n    for limit in [");
        locals.push_str(
            &budgets
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        );
        locals.push_str(
            r#"] :
    tostring(limit) => (
      trim(substr(local.dodeploy_project, 0, limit), "-") != "" ? trim(substr(local.dodeploy_project, 0, limit), "-") : substr("app", 0, limit)
    )
  }
"#,
        );
    }
    locals.push_str("}\n");
    if let Some(providers) = files.get_mut("providers.tf") {
        providers.push_str(&locals);
    }
}
