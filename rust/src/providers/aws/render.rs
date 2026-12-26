use super::*;

pub(super) struct SectionResult {
    pub(super) content: String,
    pub(super) diagnostics: Vec<Diagnostic>,
}

pub(super) fn render_sections(sections: Vec<(String, Result<String, String>)>) -> SectionResult {
    let mut chunks = Vec::new();
    let mut diagnostics = Vec::new();
    for (name, result) in sections {
        match result {
            Ok(content) => chunks.push(content),
            Err(error) => {
                diagnostics.push(Diagnostic::warning(
                    DiagnosticStage::Render,
                    format!("section \"{name}\" failed: {error}"),
                ));
                chunks.push(format!(
                    "# TODO(dodeploy): section \"{name}\" failed to render"
                ));
            }
        }
    }
    let content = chunks
        .into_iter()
        .filter(|chunk| !chunk.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    SectionResult {
        content,
        diagnostics,
    }
}

pub(super) fn render_impl(ir: &ProjectIR) -> RenderResult {
    let mut diagnostics = Vec::new();
    let dup_error = duplicate_label_message(ir).or_else(|| discovery_collision_error(ir));
    if let Some(message) = &dup_error {
        diagnostics.push(Diagnostic {
            stage: DiagnosticStage::Render,
            severity: DiagnosticSeverity::Error,
            message: message.clone(),
            rule_id: None,
        });
    }

    for datastore in &ir.datastores {
        if datastore.engine == DatastoreEngine::Postgres
            || datastore.engine == DatastoreEngine::Mysql
        {
            diagnostics.extend(resolve_database_version(ProviderId::Aws, datastore).diagnostics);
        }
    }

    let fargate_units = fargate_unit_indices(ir);
    let routes = public_routes(ir);
    let mut route_todos = Vec::new();
    for &unit_idx in &fargate_units {
        let unit = &ir.compute[unit_idx];
        for (port_idx, port) in unit.ports.iter().enumerate() {
            if !port.public {
                continue;
            }
            if routes
                .iter()
                .any(|route| route.unit_idx == unit_idx && route.port_idx == port_idx)
            {
                continue;
            }
            let reason = if port.protocol == Protocol::Udp {
                "UDP/non-HTTP routing requires a manually configured NLB"
            } else {
                "ambiguous or unsupported public route (unique Compose host ports and at most five HTTP target groups per service required)"
            };
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Render,
                format!("{}:{}: {reason}", quote(&unit.name), port.container),
            ));
            route_todos.push(format!(
                "# TODO(dodeploy): {}:{}: {reason}",
                json_string(&unit.name),
                port.container
            ));
        }
    }
    if dup_error.is_some() {
        route_todos.clear();
    }
    for &unit_idx in &fargate_units {
        let unit = &ir.compute[unit_idx];
        let size = fargate_size(unit);
        if !size.adjustments.is_empty() {
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Render,
                format!(
                    "{}: requested task size is not a supported Fargate combination — snapped {}",
                    quote(&unit.name),
                    size.adjustments.join(", ")
                ),
            ));
        }
    }
    for &unit_idx in &apprunner_unit_indices(ir) {
        let unit = &ir.compute[unit_idx];
        if unit
            .entrypoint
            .as_ref()
            .is_some_and(|entrypoint| !entrypoint.is_empty())
        {
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Render,
                format!(
                    "{}: entrypoint is not supported by App Runner and was dropped; bake it into the image or use command (rendered as start_command) instead",
                    quote(&unit.name)
                ),
            ));
        }
    }
    if !routes.is_empty() && dup_error.is_none() && ir.meta.budget == Budget::Production {
        diagnostics.push(Diagnostic::warning(
            DiagnosticStage::Render,
            "production public web routes require var.certificate_arn; the ALB provides no application-level auth or AWS WAF; review app auth/WAF before production exposure".to_string(),
        ));
    } else if !routes.is_empty() && dup_error.is_none() {
        diagnostics.push(Diagnostic::warning(
            DiagnosticStage::Render,
            "public web routes listen on HTTP unless var.certificate_arn is set — TLS is not guaranteed by default, and the ALB provides no application-level auth or AWS WAF; configure certificate_arn and review app auth/WAF before production exposure".to_string(),
        ));
    }
    for (unit_idx, unit) in ir.compute.iter().enumerate() {
        if fargate_units.contains(&unit_idx) {
            continue;
        }
        for key in &unit.secrets {
            if matches!(
                unit.target,
                Some(ComputeTarget::Ec2 | ComputeTarget::Apprunner)
            ) {
                // Supported runtime secrets are injected automatically; unsupported
                // names are reported by collect_notes.
                continue;
            }
            let target = match unit.target {
                Some(ComputeTarget::Ec2) => "manual provisioning on the EC2 box",
                Some(ComputeTarget::Apprunner) => "App Runner secrets configuration",
                _ => "ECS execution role permissions",
            };
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Render,
                format!(
                    "{}: secret {} requires manual Secrets Manager injection and {target}",
                    quote(&unit.name),
                    quote(key)
                ),
            ));
        }
    }
    for storage in &ir.storage {
        if storage.kind == StorageKind::SharedVolume || storage.kind == StorageKind::LocalVolume {
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Render,
                format!(
                    "volume {} deferred: IR lacks container mount paths; configure persistent mounts manually",
                    quote(&storage.name)
                ),
            ));
        }
    }
    if !ec2_unit_indices(ir).is_empty() {
        diagnostics.push(Diagnostic {
            stage: DiagnosticStage::Render,
            severity: DiagnosticSeverity::Info,
            message: "ec2 box is a single point of failure (no HA) — cheapest option".to_string(),
            rule_id: None,
        });
        if fargate_units.is_empty() {
            diagnostics.push(Diagnostic {
                stage: DiagnosticStage::Render,
                severity: DiagnosticSeverity::Info,
                message: "private subnets + NAT gateway (~$$/mo) are unused by EC2-only computes — remove network pieces manually if unneeded".to_string(),
                rule_id: None,
            });
        }
    }

    let network = if dup_error.is_some() {
        render_sections(vec![
            ("vpc".to_string(), Ok(vpc_section())),
            ("routing".to_string(), Ok(routing_section(ir))),
        ])
    } else {
        render_sections(vec![
            ("vpc".to_string(), Ok(vpc_section())),
            ("routing".to_string(), Ok(routing_section(ir))),
            ("alb".to_string(), Ok(alb_section(ir))),
            ("security-groups".to_string(), Ok(sg_section(ir))),
            ("service-discovery".to_string(), Ok(discovery_section(ir))),
        ])
    };
    let compute = if dup_error.is_some() {
        SectionResult {
            content: String::new(),
            diagnostics: Vec::new(),
        }
    } else {
        render_sections(vec![
            ("container-registry".to_string(), Ok(ecr_section(ir))),
            ("ecs-cluster".to_string(), Ok(ecs_cluster_section(ir))),
            ("secrets".to_string(), Ok(secrets_section(ir))),
            ("logging".to_string(), Ok(logging_section(ir))),
            ("task-definitions".to_string(), Ok(task_def_section(ir))),
            ("ecs-services".to_string(), Ok(ecs_service_section(ir))),
            ("monitoring".to_string(), Ok(monitoring_section(ir))),
            ("stateful".to_string(), stateful_section(ir)),
        ])
    };
    let data = if dup_error.is_some() {
        SectionResult {
            content: String::new(),
            diagnostics: Vec::new(),
        }
    } else {
        let mut data_sections = vec![(
            "datastore-network".to_string(),
            Ok(datastore_network_section(ir)),
        )];
        for datastore in &ir.datastores {
            data_sections.push((
                format!("datastore-{}", datastore.name),
                Ok(datastore_block(ir, datastore)),
            ));
        }
        for storage in &ir.storage {
            data_sections.push((
                format!("storage-{}", storage.name),
                Ok(storage_block(storage, ir)),
            ));
        }
        render_sections(data_sections)
    };

    diagnostics.extend(network.diagnostics);
    diagnostics.extend(compute.diagnostics);
    diagnostics.extend(data.diagnostics);

    let mut files: IndexMap<String, String> = IndexMap::new();
    files.insert("providers.tf".to_string(), providers_tf(ir));
    files.insert(
        "variables.tf".to_string(),
        variables_tf(ir, dup_error.is_none()),
    );
    files.insert(
        "network.tf".to_string(),
        match &dup_error {
            Some(error) => format!("{HEADER}# TODO(dodeploy): {error}\n{}", network.content),
            None => format!("{HEADER}{}\n{}", route_todos.join("\n"), network.content),
        },
    );
    files.insert(
        "compute.tf".to_string(),
        match &dup_error {
            Some(error) => format!("{HEADER}# TODO(dodeploy): {error}\n"),
            None => format!("{HEADER}{}", compute.content),
        },
    );
    files.insert(
        "data.tf".to_string(),
        match &dup_error {
            Some(error) => format!("{HEADER}# TODO(dodeploy): {error}\n"),
            None => format!("{HEADER}{}", data.content),
        },
    );
    files.insert(
        "outputs.tf".to_string(),
        match &dup_error {
            Some(error) => format!("{HEADER}# TODO(dodeploy): {error}\n"),
            None => outputs_tf(ir),
        },
    );
    if !ec2_unit_indices(ir).is_empty() {
        files.insert(
            "ec2.tf".to_string(),
            match &dup_error {
                Some(error) => format!("{HEADER}# TODO(dodeploy): {error}\n"),
                None => format!("{HEADER}{}", ec2_box_section(ir)),
            },
        );
    }
    if !apprunner_unit_indices(ir).is_empty() {
        files.insert(
            "apprunner.tf".to_string(),
            match &dup_error {
                Some(error) => format!(
                    "{HEADER}# TODO(dodeploy): {error}\ndata \"aws_partition\" \"current\" {{}}\n"
                ),
                None => format!("{HEADER}{}", apprunner_section(ir)),
            },
        );
    }

    if dup_error.is_none() {
        let notes = collect_notes(ir);
        diagnostics.extend(notes.diagnostics);
        for (name, lines) in [
            ("compute.tf", notes.compute),
            ("data.tf", notes.data),
            ("network.tf", notes.network),
        ] {
            if !lines.is_empty()
                && let Some(file) = files.get_mut(name)
            {
                if !file.ends_with('\n') {
                    file.push('\n');
                }
                file.push_str(&lines.join("\n"));
                file.push('\n');
            }
        }
    }
    if let Some(compute) = files.get_mut("compute.tf")
        && !compute.is_empty()
        && !compute.ends_with('\n')
    {
        compute.push('\n');
    }
    add_naming_locals(ir, &mut files);

    RenderResult {
        files: align_files(files),
        diagnostics,
    }
}
