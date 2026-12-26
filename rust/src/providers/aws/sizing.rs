use super::*;

pub(super) fn recommendation(
    rule_id: &str,
    severity: RecommendationSeverity,
    message: String,
    rationale: &str,
    cost_tier: CostTier,
) -> Recommendation {
    Recommendation {
        rule_id: rule_id.to_string(),
        severity,
        message,
        rationale: rationale.to_string(),
        cost_tier: Some(cost_tier),
        accepted: None,
    }
}

pub(super) fn is_fargate_target(unit: &crate::ir::ComputeUnit) -> bool {
    unit.target.is_none() || unit.target == Some(ComputeTarget::Fargate)
}

pub(super) fn unique_push(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|item| item == value) {
        values.push(value.to_string());
    }
}

pub(super) fn recommendations_impl(ir: &ProjectIR) -> Vec<Recommendation> {
    let mut out = Vec::new();

    for unit in &ir.compute {
        if unit.kind == ComputeKind::Web && is_fargate_target(unit) {
            out.push(recommendation(
                "aws.compute.web-fargate",
                RecommendationSeverity::Suggestion,
                format!(
                    "Service \"{}\": run on ECS Fargate behind an Application Load Balancer",
                    unit.name
                ),
                "Stateless container with public ports maps to Fargate tasks behind an ALB — no servers to manage, pay per use",
                CostTier::Medium,
            ));
        }
    }

    for unit in &ir.compute {
        if (unit.kind == ComputeKind::Worker || unit.kind == ComputeKind::Cron)
            && is_fargate_target(unit)
        {
            out.push(recommendation(
                "aws.compute.worker-fargate",
                RecommendationSeverity::Suggestion,
                format!("Service \"{}\": run on ECS Fargate", unit.name),
                "Internal container with no public ports runs as a Fargate service without a load balancer",
                CostTier::Medium,
            ));
        }
    }

    for unit in &ir.compute {
        if unit.target == Some(ComputeTarget::Ec2) {
            out.push(recommendation(
                "aws.compute.ec2-box",
                RecommendationSeverity::Suggestion,
                format!(
                    "Service \"{}\": run on a single EC2 box ($ — cheapest, no HA)",
                    unit.name
                ),
                "Single-VM docker deployment is the cheapest option but creates a single point of failure; use it for dev, hobby, or cost-constrained workloads",
                CostTier::Low,
            ));
        }
    }

    for unit in &ir.compute {
        if unit.target == Some(ComputeTarget::Apprunner) {
            out.push(recommendation(
                "aws.compute.app-runner",
                RecommendationSeverity::Suggestion,
                format!(
                    "Service \"{}\": run on App Runner ($$ — managed, web only, needs a pushed image)",
                    unit.name
                ),
                "App Runner is a managed container service for web workloads; it removes server management but requires a built image in ECR",
                CostTier::Low,
            ));
        }
    }

    for unit in &ir.compute {
        if unit.kind == ComputeKind::Stateful {
            out.push(recommendation(
                "aws.compute.stateful-ec2",
                RecommendationSeverity::Warning,
                format!(
                    "Service \"{}\": run on EC2 (auto-scaling group) — Fargate does not support stateful/host workloads",
                    unit.name
                ),
                "Stateful services need persistent host state or privileged operations that Fargate does not support; EC2 with an ASG keeps replacement automated",
                CostTier::Low,
            ));
        }
    }

    for datastore in &ir.datastores {
        if datastore.engine == DatastoreEngine::Postgres {
            let version = datastore
                .version
                .as_deref()
                .filter(|value| !value.is_empty())
                .map(|value| format!(" {value}"))
                .unwrap_or_default();
            out.push(recommendation(
                "aws.datastore.postgres-rds",
                RecommendationSeverity::Suggestion,
                format!(
                    "Database \"{}\": Amazon RDS for PostgreSQL{version}",
                    datastore.name
                ),
                "Managed backups, patching and failover; running Postgres as a container in production means administering it yourself",
                CostTier::Medium,
            ));
        }
    }

    for datastore in &ir.datastores {
        if datastore.engine == DatastoreEngine::Mysql {
            out.push(recommendation(
                "aws.datastore.mysql-rds",
                RecommendationSeverity::Suggestion,
                format!(
                    "Database \"{}\": Amazon RDS for MySQL/MariaDB",
                    datastore.name
                ),
                "Managed relational database with automated backups and failover",
                CostTier::Medium,
            ));
        }
    }

    for datastore in &ir.datastores {
        if datastore.engine == DatastoreEngine::Redis {
            out.push(recommendation(
                "aws.datastore.redis-elasticache",
                RecommendationSeverity::Suggestion,
                format!("Cache \"{}\": Amazon ElastiCache for Redis", datastore.name),
                "Managed in-memory cache with replication and failover; no Redis administration",
                CostTier::Medium,
            ));
        }
    }

    for datastore in &ir.datastores {
        if datastore.engine == DatastoreEngine::Mongodb {
            out.push(recommendation(
                "aws.datastore.mongodb-documentdb",
                RecommendationSeverity::Suggestion,
                format!(
                    "Database \"{}\": Amazon DocumentDB (Mongo-compatible)",
                    datastore.name
                ),
                "Managed document database with MongoDB API compatibility — verify your driver/features are supported before migrating",
                CostTier::Medium,
            ));
        }
    }

    if ir.datastores.is_empty() {
        let hints = find_database_hints(ir);
        if !hints.is_empty() {
            let mut unique = Vec::new();
            for hint in &hints {
                unique_push(&mut unique, hint);
            }
            out.push(recommendation(
                "aws.gap.missing-database",
                RecommendationSeverity::Warning,
                "No database service found, but configuration references one — add a managed database (Amazon RDS) or confirm an external endpoint".to_string(),
                &format!(
                    "Detected database references ({}); Docker Compose stacks that need a database should declare it",
                    unique.join(", ")
                ),
                CostTier::Medium,
            ));
        }
    }

    for storage in &ir.storage {
        if storage.kind == StorageKind::SharedVolume {
            let shared_by = if storage.shared_by.is_empty() {
                "services".to_string()
            } else {
                storage.shared_by.join(", ")
            };
            out.push(recommendation(
                "aws.storage.shared-volume-efs",
                RecommendationSeverity::Suggestion,
                format!(
                    "Volume \"{}\": Amazon EFS (shared by {shared_by})",
                    storage.name
                ),
                "Shared named volumes used by multiple services need a network file system; EFS mounts across Fargate tasks and EC2",
                CostTier::Medium,
            ));
        }
    }

    for storage in &ir.storage {
        if storage.kind == StorageKind::StaticAssets || storage.kind == StorageKind::Uploads {
            let suffix = if storage.kind == StorageKind::StaticAssets {
                " + CloudFront"
            } else {
                ""
            };
            out.push(recommendation(
                "aws.storage.static-s3",
                RecommendationSeverity::Suggestion,
                format!("Storage \"{}\": Amazon S3{suffix}", storage.name),
                "Object storage is cheaper and more durable than file servers for static assets and user uploads",
                CostTier::Low,
            ));
        }
    }

    if ir.network.service_discovery {
        out.push(recommendation(
            "aws.network.service-discovery-cloudmap",
            RecommendationSeverity::Suggestion,
            "Service discovery: AWS Cloud Map".to_string(),
            "Compose service names resolve over the internal network; Cloud Map provides the same DNS-based service discovery",
            CostTier::Low,
        ));
    }

    let mut secret_keys = Vec::new();
    for unit in &ir.compute {
        for key in &unit.secrets {
            unique_push(&mut secret_keys, key);
        }
    }
    if !secret_keys.is_empty() {
        out.push(recommendation(
            "aws.secrets.secrets-manager",
            RecommendationSeverity::Suggestion,
            format!(
                "Secrets: AWS Secrets Manager ({} detected)",
                secret_keys.len()
            ),
            "Environment variables holding credentials should live in Secrets Manager and be injected at runtime, not baked into images",
            CostTier::Low,
        ));
    }

    let builders: Vec<&str> = ir
        .compute
        .iter()
        .filter(|unit| unit.build_context.is_some())
        .map(|unit| unit.name.as_str())
        .collect();
    if !builders.is_empty() {
        let names = builders
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        out.push(recommendation(
            "aws.build.ecr",
            RecommendationSeverity::Info,
            format!("Container registry: Amazon ECR for {names}"),
            "Compose build contexts need a registry to deploy from; ECR is the native AWS option and integrates with ECS task definitions",
            CostTier::Free,
        ));
    }

    out
}

pub(super) struct Route {
    pub(super) unit_idx: usize,
    pub(super) port_idx: usize,
    pub(super) label: String,
    pub(super) target_label: String,
}

pub(super) struct FargateSize {
    pub(super) cpu: i64,
    pub(super) memory: i64,
    pub(super) adjustments: Vec<String>,
}

pub(super) fn fargate_size(unit: &crate::ir::ComputeUnit) -> FargateSize {
    let want_cpu = unit
        .cpu
        .map(|cpu| ((cpu * 1024.0).round() as i64).max(1))
        .unwrap_or(512);
    let want_mem = unit.memory_mb.map(|memory| memory as i64).unwrap_or(1024);
    let (cpu, min_mem, max_mem) = FARGATE_SIZES
        .iter()
        .find(|(cpu, _, max)| *cpu >= want_cpu && want_mem <= *max)
        .copied()
        .unwrap_or(FARGATE_SIZES[6]);
    let step = if cpu <= 256 {
        512
    } else if cpu >= 8192 {
        4096
    } else {
        1024
    };
    let rounded = ((want_mem + step / 2) / step) * step;
    let memory = max_mem.min(min_mem.max(rounded));
    let mut adjustments = Vec::new();
    if cpu != want_cpu {
        adjustments.push(format!("cpu {want_cpu} → {cpu}"));
    }
    if memory != want_mem {
        adjustments.push(format!("memory {want_mem}MiB → {memory}MiB"));
    }
    FargateSize {
        cpu,
        memory,
        adjustments,
    }
}

pub(super) fn fargate_unit_indices(ir: &ProjectIR) -> Vec<usize> {
    ir.compute
        .iter()
        .enumerate()
        .filter(|(_, unit)| unit.kind != ComputeKind::Stateful && is_fargate_target(unit))
        .map(|(index, _)| index)
        .collect()
}

pub(super) fn ec2_unit_indices(ir: &ProjectIR) -> Vec<usize> {
    ir.compute
        .iter()
        .enumerate()
        .filter(|(_, unit)| unit.target == Some(ComputeTarget::Ec2))
        .map(|(index, _)| index)
        .collect()
}

pub(super) fn apprunner_unit_indices(ir: &ProjectIR) -> Vec<usize> {
    ir.compute
        .iter()
        .enumerate()
        .filter(|(_, unit)| unit.target == Some(ComputeTarget::Apprunner))
        .map(|(index, _)| index)
        .collect()
}

pub(super) fn public_routes(ir: &ProjectIR) -> Vec<Route> {
    let fargate_units = fargate_unit_indices(ir);
    let mut ports: Vec<(usize, usize)> = Vec::new();
    for &unit_idx in &fargate_units {
        for (port_idx, port) in ir.compute[unit_idx].ports.iter().enumerate() {
            if port.public {
                ports.push((unit_idx, port_idx));
            }
        }
    }
    let mut routes = Vec::new();
    for &(unit_idx, port_idx) in &ports {
        let unit = &ir.compute[unit_idx];
        let port = &unit.ports[port_idx];
        if unit.kind != ComputeKind::Web || port.protocol != Protocol::Tcp {
            continue;
        }
        let Some(host) = port.host else {
            continue;
        };
        let host_count = ports
            .iter()
            .filter(|&&(other_unit, other_port)| {
                ir.compute[other_unit].ports[other_port].host == Some(host)
            })
            .count();
        if host_count != 1 {
            continue;
        }
        let public_tcp_count = unit
            .ports
            .iter()
            .filter(|item| item.public && item.protocol == Protocol::Tcp)
            .count();
        if public_tcp_count > 5 {
            continue;
        }
        let label = format!("{}_{}", tf_name(&unit.name), host);
        let target_label = if unit.ports.iter().filter(|item| item.public).count() == 1 {
            tf_name(&unit.name)
        } else {
            format!("{}_{}", tf_name(&unit.name), host)
        };
        routes.push(Route {
            unit_idx,
            port_idx,
            label,
            target_label,
        });
    }
    routes
}

pub(super) fn protocol_str(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Tcp => "tcp",
        Protocol::Udp => "udp",
    }
}

pub(super) fn unit_image(unit: &crate::ir::ComputeUnit) -> String {
    if needs_ecr(unit) {
        let label = tf_name(&unit.name);
        let reference = ecr_image_reference(unit.image.as_deref());
        return format!("\"${{aws_ecr_repository.{label}.repository_url}}{reference}\"");
    }
    quote(unit.image.as_deref().unwrap_or_default())
}

/// Suffix appended to an ECR repository URL, preserving any digest pin.
pub(super) fn ecr_image_reference(image: Option<&str>) -> String {
    if let Some((named, digest)) = image.and_then(|image| image.split_once('@')) {
        let last = named.rsplit('/').next().unwrap_or(named);
        let tag = last
            .rsplit_once(':')
            .map(|(_, tag)| tag)
            .filter(|tag| !tag.is_empty());
        return match tag {
            Some(tag) => format!(
                ":{}@{}",
                escape_template_literal(tag),
                escape_template_literal(digest)
            ),
            None => format!("@{}", escape_template_literal(digest)),
        };
    }
    format!(":{}", escape_template_literal(image_tag(image)))
}

pub(super) fn needs_ecr(unit: &crate::ir::ComputeUnit) -> bool {
    let Some(image) = &unit.image else {
        return true;
    };
    let registry = image
        .split_once('/')
        .map(|(host, _)| host)
        .filter(|host| host.contains('.') || host.contains(':') || *host == "localhost");
    if let Some(registry) = registry {
        let host = registry.split(':').next().unwrap_or(registry);
        return matches!(host, "localhost" | "127.0.0.1");
    }
    let local_tag = image
        .split('@')
        .next()
        .unwrap_or(image)
        .rsplit('/')
        .next()
        .and_then(|last| last.rsplit_once(':'))
        .is_some_and(|(_, tag)| tag == "local");
    unit.build_context.is_some() || local_tag
}

pub(super) fn image_tag(image: Option<&str>) -> &str {
    let Some(image) = image else {
        return "latest";
    };
    let without_digest = image.split('@').next().unwrap_or(image);
    let last = without_digest.rsplit('/').next().unwrap_or(without_digest);
    match last.rsplit_once(':') {
        Some((_, tag)) if !tag.is_empty() => tag,
        _ => "latest",
    }
}

pub(super) fn truncate_label(label: &str, max_len: usize) -> String {
    let mut out: String = label.chars().take(max_len).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "app".chars().take(max_len.max(1)).collect()
    } else {
        out
    }
}

/// Raw HCL template body (without surrounding quotes) for a project/environment scoped name.
pub(super) fn scoped_template(_ir: &ProjectIR, suffix: &str, max_len: usize) -> String {
    // Reserve two hyphens plus the longest validated environment value (8 chars).
    let available = max_len.saturating_sub(10).max(2);
    let suffix_label = tf_name(suffix);
    let suffix_cap = available.saturating_sub(1).max(1);
    let suffix_label = truncate_unique_suffix(&suffix_label, suffix_cap);
    let project_budget = available.saturating_sub(suffix_label.len()).max(1);
    format!(
        "${{local.dodeploy_project_prefix[\"{project_budget}\"]}}-${{var.environment}}-{suffix_label}"
    )
}

fn truncate_unique_suffix(label: &str, max_len: usize) -> String {
    if label.len() <= max_len {
        return label.to_string();
    }
    let hash = short_hash(label);
    if max_len <= hash.len() + 1 {
        return label.chars().take(max_len).collect();
    }
    let stem = truncate_label(label, max_len - hash.len() - 1);
    format!("{stem}-{hash}")
}

fn short_hash(value: &str) -> String {
    let mut hash: u32 = 2_166_136_261;
    for byte in value.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    format!("{hash:08x}")
}

/// Quoted HCL string template for a project/environment scoped name.
pub(super) fn scoped_name(ir: &ProjectIR, suffix: &str, max_len: usize) -> String {
    format!("\"{}\"", scoped_template(ir, suffix, max_len))
}

pub(super) fn escape_template_literal(value: &str) -> String {
    let quoted = quote(value);
    quoted[1..quoted.len() - 1].to_string()
}

pub(super) fn secret_var_name(service: &str, key: &str) -> String {
    let mut out = String::new();
    for ch in format!("{service}_{key}").chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, '_');
    }
    if matches!(
        out.as_str(),
        "project_name"
            | "environment"
            | "region"
            | "vpc_cidr"
            | "certificate_arn"
            | "db_password"
            | "redis_password"
            | "alarm_email"
            | "nat_gateway_per_az"
    ) {
        out.push_str("_secret");
    }
    out
}

pub(super) fn secret_resource_label(service: &str, env_name: &str) -> String {
    format!(
        "secret_{}",
        secret_var_name(service, env_name).to_ascii_lowercase()
    )
}

pub(super) fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(super) fn escape_template_markers(value: &str) -> String {
    value.replace("${", "$${").replace("%{", "%%{")
}

pub(super) fn template_json_string(value: &str) -> String {
    json_string(&escape_template_markers(value))
}

pub(super) fn is_safe_secret_key(key: &str) -> bool {
    let mut chars = key.chars();
    matches!(chars.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

pub(super) fn secret_key_token(key: &str) -> String {
    if is_safe_secret_key(key) {
        key.to_string()
    } else {
        template_json_string(key)
    }
}

pub(super) fn duplicate_label_message(ir: &ProjectIR) -> Option<String> {
    let names: Vec<String> = ir.compute.iter().map(|unit| unit.name.clone()).collect();
    if let Some(error) = duplicate_label_error(&names, "service") {
        return Some(error);
    }
    let datastore_names: Vec<String> = ir.datastores.iter().map(|d| d.name.clone()).collect();
    if let Some(error) = duplicate_label_error(&datastore_names, "datastore") {
        return Some(error);
    }
    let storage_names: Vec<String> = ir.storage.iter().map(|s| s.name.clone()).collect();
    if let Some(error) = duplicate_label_error(&storage_names, "storage") {
        return Some(error);
    }
    let mut combined = names;
    combined.extend(datastore_names);
    combined.extend(storage_names);
    duplicate_label_error(&combined, "service, datastore or storage")
}
