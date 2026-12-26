use super::*;
use crate::providers::connections as common;

pub(super) struct SecretSpec {
    pub(super) unit_idx: usize,
    pub(super) key: String,
    pub(super) env_name: String,
    pub(super) label: String,
    pub(super) var_name: Option<String>,
    pub(super) value_expr: String,
}

pub(super) fn ecs_cluster_section(ir: &ProjectIR) -> String {
    if fargate_unit_indices(ir).is_empty() {
        return String::new();
    }
    let mut out = String::from(
        r#"data "aws_partition" "current" {}

# AmazonECSTaskExecutionRolePolicy grants ECR image pull and CloudWatch Logs permissions.
resource "aws_iam_role" "ecs_execution" {
  name = "#,
    );
    out.push_str(&scoped_name(ir, "ecs-execution", 64));
    out.push_str(
        r#"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Principal = { Service = "ecs-tasks.amazonaws.com" }
      Action = "sts:AssumeRole"
    }]
  })
}

resource "aws_iam_role_policy_attachment" "ecs_execution" {
  role       = aws_iam_role.ecs_execution.name
  policy_arn = "arn:${data.aws_partition.current.partition}:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy"
}

"#,
    );
    let fargate = fargate_unit_indices(ir);
    let specs: Vec<_> = secret_specs(ir)
        .into_iter()
        .filter(|spec| fargate.contains(&spec.unit_idx))
        .collect();
    if !specs.is_empty() {
        let resources = specs
            .iter()
            .map(|spec| format!("aws_secretsmanager_secret.{}.arn", spec.label))
            .collect::<Vec<_>>()
            .join(",\n        ");
        out.push_str(&format!(
            r#"resource "aws_iam_role_policy" "ecs_secrets" {{
  name = {}
  role = aws_iam_role.ecs_execution.name
  policy = jsonencode({{
    Version = "2012-10-17"
    Statement = [{{
      Effect   = "Allow"
      Action   = ["secretsmanager:GetSecretValue"]
      Resource = [
        {resources}
      ]
    }}]
  }})
}}

"#,
            scoped_name(ir, "ecs-secrets", 128)
        ));
    }
    out.push_str(&format!(
        "resource \"aws_ecs_cluster\" \"main\" {{\n  name = {}\n}}",
        scoped_name(ir, "cluster", 255)
    ));
    out
}

pub(super) fn task_def_section(ir: &ProjectIR) -> String {
    let units = fargate_unit_indices(ir);
    if units.is_empty() {
        return String::new();
    }
    units
        .iter()
        .map(|&unit_idx| task_definition_block(ir, unit_idx))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn task_definition_block(ir: &ProjectIR, unit_idx: usize) -> String {
    let unit = &ir.compute[unit_idx];
    let label = tf_name(&unit.name);
    let size = fargate_size(unit);
    let mut attributes = vec![
        format!("      name      = {}", quote(&label)),
        format!("      image     = {}", unit_image(unit)),
        "      essential = true".to_string(),
    ];
    if let Some(entrypoint) = &unit.entrypoint {
        let quoted = entrypoint
            .iter()
            .map(|value| quote(value))
            .collect::<Vec<_>>()
            .join(", ");
        attributes.push(format!("      entryPoint = [{quoted}]"));
    }
    if let Some(command) = &unit.command {
        let quoted = command
            .iter()
            .map(|value| quote(value))
            .collect::<Vec<_>>()
            .join(", ");
        attributes.push(format!("      command    = [{quoted}]"));
    }
    if let Some(port_mappings) = port_mappings(unit) {
        attributes.push(format!("      {port_mappings}"));
    }
    let environment = container_environment(ir, unit);
    if !environment.is_empty() {
        attributes.push(environment);
    }
    let secrets = container_secrets(ir, unit_idx);
    if !secrets.is_empty() {
        attributes.push(secrets);
    }
    attributes.push(log_configuration(&label));
    let depends_on = secret_version_depends_on(ir, unit_idx);
    let ca = needs_database_ca(ir, unit);
    let mut initializer = String::new();
    if ca {
        use crate::providers::connection_options::{CA_DIRECTORY, CA_PATH, CA_VARIABLE};
        attributes.push(
            "      dependsOn = [{ containerName = \"dodeploy-ca-init\", condition = \"SUCCESS\" }]"
                .to_string(),
        );
        attributes.push(format!(
            "      mountPoints = [{{ sourceVolume = \"dodeploy-ca\", containerPath = {}, readOnly = true }}]",
            quote(CA_DIRECTORY)
        ));
        let script = format!("printf '%s\\n' \"$DODEPLOY_CA\" > {CA_PATH} && chmod 644 {CA_PATH}");
        initializer = format!(
            ",\n    {{\n      name        = \"dodeploy-ca-init\"\n      image       = {}\n      essential   = false\n      entryPoint  = [\"/bin/sh\", \"-c\"]\n      command     = [{}]\n      environment = [{{ name = \"DODEPLOY_CA\", value = var.{CA_VARIABLE} }}]\n      mountPoints = [{{ sourceVolume = \"dodeploy-ca\", containerPath = {}, readOnly = false }}]\n    }}",
            unit_image(unit),
            quote(&script),
            quote(CA_DIRECTORY)
        );
    }
    let mut out = format!(
        "resource \"aws_ecs_task_definition\" \"{label}\" {{\n  family                   = {}\n  requires_compatibilities = [\"FARGATE\"]\n  network_mode             = \"awsvpc\"\n  execution_role_arn       = aws_iam_role.ecs_execution.arn\n  cpu                      = \"{}\"\n  memory                   = \"{}\"\n  container_definitions    = jsonencode([\n    {{\n{}\n    }}{initializer}\n  ])\n",
        scoped_name(ir, &label, 255),
        size.cpu,
        size.memory,
        attributes.join("\n")
    );
    if ca {
        out.push_str("  volume {\n    name = \"dodeploy-ca\"\n  }\n");
    }
    if !depends_on.is_empty() {
        out.push_str(&format!("  depends_on = [{depends_on}]\n"));
    }
    out.push('}');
    out
}

fn port_mappings(unit: &ComputeUnit) -> Option<String> {
    if unit.ports.is_empty() {
        return None;
    }
    let mut seen: Vec<(u16, Protocol)> = Vec::new();
    let mut items = Vec::new();
    for port in &unit.ports {
        let key = (port.container, port.protocol);
        if !seen.contains(&key) {
            seen.push(key);
            items.push(format!(
                "{{ containerPort = {}, protocol = {} }}",
                port.container,
                quote(protocol_str(port.protocol))
            ));
        }
    }
    Some(format!("portMappings = [{}]", items.join(", ")))
}

fn container_environment(ir: &ProjectIR, unit: &ComputeUnit) -> String {
    let mut env_lines = Vec::new();
    for (key, value) in &unit.env {
        if is_aws_secret(ir, unit, key, value) {
            continue;
        }
        let value = translate_env(ir, unit, key, value);
        env_lines.push(format!(
            "        {{ name = {}, value = {} }},",
            quote(key),
            value.hcl()
        ));
    }
    if needs_database_ca(ir, unit) {
        env_lines.push(format!(
            "        {{ name = {}, value = var.{} }},",
            quote(&crate::providers::connection_options::ca_env_name(unit)),
            crate::providers::connection_options::CA_VARIABLE
        ));
    }
    if env_lines.is_empty() {
        String::new()
    } else {
        format!("      environment = [\n{}\n      ]", env_lines.join("\n"))
    }
}

fn container_secrets(ir: &ProjectIR, unit_idx: usize) -> String {
    let lines = secret_specs(ir)
        .into_iter()
        .filter(|spec| spec.unit_idx == unit_idx)
        .map(|spec| {
            format!(
                "        {{ name = {}, valueFrom = aws_secretsmanager_secret.{}.arn }},",
                quote(&spec.env_name),
                spec.label
            )
        })
        .collect::<Vec<_>>();
    if lines.is_empty() {
        String::new()
    } else {
        format!("      secrets = [\n{}\n      ]", lines.join("\n"))
    }
}

fn secret_version_depends_on(ir: &ProjectIR, unit_idx: usize) -> String {
    secret_specs(ir)
        .into_iter()
        .filter(|spec| spec.unit_idx == unit_idx)
        .map(|spec| format!("aws_secretsmanager_secret_version.{}", spec.label))
        .collect::<Vec<_>>()
        .join(", ")
}

fn log_configuration(label: &str) -> String {
    format!(
        "      logConfiguration = {{\n        logDriver = \"awslogs\"\n        options = {{\n          \"awslogs-group\"         = aws_cloudwatch_log_group.{label}.name\n          \"awslogs-region\"        = var.region\n          \"awslogs-stream-prefix\" = \"ecs\"\n        }}\n      }}"
    )
}

pub(super) fn logging_section(ir: &ProjectIR) -> String {
    fargate_unit_indices(ir)
        .iter()
        .map(|&unit_idx| {
            let unit = &ir.compute[unit_idx];
            let label = tf_name(&unit.name);
            let name = scoped_template(ir, &label, 500);
            let retention = match ir.meta.budget {
                Budget::Cheapest => 7,
                Budget::Balanced => 14,
                Budget::Production => 30,
            };
            format!(
                "resource \"aws_cloudwatch_log_group\" \"{label}\" {{\n  name = \"/ecs/{name}\"\n  retention_in_days = {retention}\n  tags = {{ Project = var.project_name }}\n}}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn ecr_section(ir: &ProjectIR) -> String {
    let units: Vec<usize> = ir
        .compute
        .iter()
        .enumerate()
        .filter(|(_, unit)| needs_ecr(unit))
        .map(|(unit_idx, _)| unit_idx)
        .collect();
    if units.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "# Two-stage deployment: first create the ECR repositories with terraform apply -target=<repository address>,\n# then build and push the images, and finally run terraform apply for the complete configuration.\n#   aws ecr get-login-password --region <region> | docker login --username AWS --password-stdin <account>.dkr.ecr.<region>.amazonaws.com\n#   docker build -t <repository_url>:<tag> <context> && docker push <repository_url>:<tag>\n",
    );
    for &unit_idx in &units {
        let unit = &ir.compute[unit_idx];
        let label = tf_name(&unit.name);
        let tag = image_tag(unit.image.as_deref());
        let context = unit.build_context.as_deref().unwrap_or("<context>");
        out.push_str(&format!(
            "# {label}: push image tag {tag} from build context {}\n",
            context.replace('\n', " ")
        ));
        if ir.meta.budget == Budget::Production {
            out.push_str(&format!(
                "# TODO(dodeploy): create aws_ecr_repository.{label} first, then build and push the image for {} before applying the remaining resources\n",
                json_string(&unit.name)
            ));
        }
        out.push_str(&format!(
            "resource \"aws_ecr_repository\" \"{label}\" {{\n  name                 = {}\n  image_tag_mutability = \"IMMUTABLE\"\n  image_scanning_configuration {{\n    scan_on_push = true\n  }}\n}}\n",
            scoped_name(ir, &label, 256)
        ));
    }
    out
}

pub(super) fn secrets_section(ir: &ProjectIR) -> String {
    secret_specs(ir)
        .iter()
        .map(|spec| {
            format!(
                "resource \"aws_secretsmanager_secret\" \"{label}\" {{\n  name = {}\n}}\n\nresource \"aws_secretsmanager_secret_version\" \"{label}\" {{\n  secret_id     = aws_secretsmanager_secret.{label}.id\n  secret_string = {expr}\n}}",
                scoped_name(ir, &spec.label, 512),
                label = spec.label,
                expr = spec.value_expr
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn has_monitoring(ir: &ProjectIR) -> bool {
    !public_routes(ir).is_empty()
        || ir.datastores.iter().any(|datastore| {
            matches!(
                datastore.engine,
                DatastoreEngine::Postgres | DatastoreEngine::Mysql
            )
        })
}

pub(super) fn monitoring_section(ir: &ProjectIR) -> String {
    if ir.meta.budget != Budget::Production {
        return String::new();
    }
    let routes = public_routes(ir);
    let relational: Vec<&Datastore> = ir
        .datastores
        .iter()
        .filter(|datastore| {
            matches!(
                datastore.engine,
                DatastoreEngine::Postgres | DatastoreEngine::Mysql
            )
        })
        .collect();
    if routes.is_empty() && relational.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "resource \"aws_sns_topic\" \"alerts\" {{\n  name = {}\n}}\n\nresource \"aws_sns_topic_subscription\" \"email\" {{\n  count     = var.alarm_email == \"\" ? 0 : 1\n  topic_arn = aws_sns_topic.alerts.arn\n  protocol  = \"email\"\n  endpoint  = var.alarm_email\n}}\n\n",
        scoped_name(ir, "alerts", 256)
    );
    if !routes.is_empty() {
        out.push_str(&format!(
            "resource \"aws_cloudwatch_metric_alarm\" \"alb_5xx\" {{\n  alarm_name          = {}\n  comparison_operator = \"GreaterThanThreshold\"\n  evaluation_periods  = 1\n  metric_name         = \"HTTPCode_ELB_5XX_Count\"\n  namespace           = \"AWS/ApplicationELB\"\n  period              = 60\n  statistic           = \"Sum\"\n  threshold           = 10\n  treat_missing_data  = \"notBreaching\"\n  alarm_description   = \"ALB 5xx responses\"\n  alarm_actions       = [aws_sns_topic.alerts.arn]\n  dimensions = {{\n    LoadBalancer = aws_lb.main.arn_suffix\n  }}\n}}\n\n",
            scoped_name(ir, "alb-5xx", 255)
        ));
    }
    for datastore in relational {
        let label = tf_name(&datastore.name);
        out.push_str(&format!(
            "resource \"aws_cloudwatch_metric_alarm\" \"cpu_{label}\" {{\n  alarm_name          = {}\n  comparison_operator = \"GreaterThanThreshold\"\n  evaluation_periods  = 2\n  metric_name         = \"CPUUtilization\"\n  namespace           = \"AWS/RDS\"\n  period              = 300\n  statistic           = \"Average\"\n  threshold           = 80\n  alarm_description   = \"RDS CPU utilization above 80%\"\n  alarm_actions       = [aws_sns_topic.alerts.arn]\n  dimensions = {{\n    DBInstanceIdentifier = aws_db_instance.{label}.identifier\n  }}\n}}\n\n",
            scoped_name(ir, &format!("{label}-cpu"), 255)
        ));
    }
    out
}

/// Whether an EC2 or App Runner secret can be delivered automatically.
pub(super) fn injectable_runtime_secret(unit: &ComputeUnit, key: &str) -> bool {
    is_safe_secret_key(key) && is_safe_secret_key(effective_secret_name(unit, key))
}

fn secret_entries(ir: &ProjectIR, units: Vec<usize>, runtime: bool) -> Vec<SecretSpec> {
    let mut entries = Vec::new();
    for unit_idx in units {
        let unit = &ir.compute[unit_idx];
        let mut emitted: Vec<&str> = Vec::new();
        for key in aws_secret_keys(ir, unit) {
            if runtime && !injectable_runtime_secret(unit, key) {
                continue;
            }
            let name = effective_secret_name(unit, key);
            if emitted.contains(&name) {
                continue;
            }
            emitted.push(name);
            entries.push(build_secret_spec(ir, unit_idx, key));
        }
        if !runtime {
            for index in 0..unit.secret_mounts.len() {
                let env_name = crate::secret_mounts::environment_name(unit, index);
                let label = secret_resource_label(&unit.name, &env_name);
                let var_name = secret_var_name(&unit.name, &env_name);
                entries.push(SecretSpec {
                    unit_idx,
                    key: env_name.clone(),
                    env_name,
                    label,
                    value_expr: format!("var.{var_name}"),
                    var_name: Some(var_name),
                });
            }
        }
    }
    entries
}

pub(super) fn secret_specs(ir: &ProjectIR) -> Vec<SecretSpec> {
    let mut specs = Vec::new();
    let mut used_labels: Vec<String> = Vec::new();
    let mut used_vars: Vec<String> = Vec::new();
    let mut reserved: Vec<String> = fixed_variables()
        .iter()
        .map(|name| name.to_string())
        .collect();
    let apprunner_variables: Vec<String> = cyclic_apprunner_targets(ir)
        .into_iter()
        .map(apprunner_host_variable)
        .collect();
    reserved.extend(apprunner_variables.iter().cloned());
    for datastore in &ir.datastores {
        reserved.push(admin_password_var(ir, datastore));
    }

    // Allocate Fargate secrets first so adding EC2 or App Runner secrets does
    // not rename existing Fargate resources or input variables.
    let fargate = secret_entries(ir, fargate_unit_indices(ir), false);
    let mut runtime_units = ec2_unit_indices(ir);
    runtime_units.extend(apprunner_unit_indices(ir));
    runtime_units.sort_unstable();
    let runtime = secret_entries(ir, runtime_units, true);

    for entries in [fargate, runtime] {
        // Reserve every original variable name so a disambiguated name cannot take
        // the name of a later, distinct secret.
        reserved.extend(entries.iter().filter_map(|spec| spec.var_name.clone()));

        for mut spec in entries {
            let base_label = spec.label.clone();
            let mut suffix = 2;
            while used_labels.contains(&spec.label) {
                spec.label = format!("{base_label}_{suffix}");
                suffix += 1;
            }
            used_labels.push(spec.label.clone());

            if let Some(base) = spec.var_name.clone() {
                let datastore_collision = ir
                    .datastores
                    .iter()
                    .any(|datastore| admin_password_var(ir, datastore) == base)
                    || fixed_variables().contains(&base.as_str())
                    || apprunner_variables.contains(&base);
                let mut name = base.clone();
                if used_vars.contains(&name) || datastore_collision {
                    let mut suffix = 2;
                    loop {
                        name = format!("{base}_{suffix}");
                        if !used_vars.contains(&name) && !reserved.contains(&name) {
                            break;
                        }
                        suffix += 1;
                    }
                }
                used_vars.push(name.clone());
                spec.value_expr = format!("var.{name}");
                spec.var_name = Some(name);
            }
            specs.push(spec);
        }
    }
    specs
}

fn build_secret_spec(ir: &ProjectIR, unit_idx: usize, key: &str) -> SecretSpec {
    let unit = &ir.compute[unit_idx];
    let env_name = effective_secret_name(unit, key).to_string();
    let label = secret_resource_label(&unit.name, &env_name);
    if let Some((Some(username), _)) = split_credentials(ir, unit, key) {
        return SecretSpec {
            unit_idx,
            key: key.to_string(),
            value_expr: quote(&username),
            env_name,
            label,
            var_name: None,
        };
    }
    if let Some(datastore) = split_password(ir, unit, key) {
        return SecretSpec {
            unit_idx,
            key: key.to_string(),
            value_expr: application_password(datastore),
            env_name,
            label,
            var_name: None,
        };
    }
    if let Some(target) = common::internal_service_url(ir, unit, key) {
        let original = &unit.env[key];
        let translated = translate_env(ir, unit, key, original);
        if translated != EnvValue::literal(original)
            && !matches!(compute_address(ir, unit, target), ComputeAddress::Manual(_))
        {
            return SecretSpec {
                unit_idx,
                key: key.to_string(),
                value_expr: translated.hcl(),
                env_name,
                label,
                var_name: None,
            };
        }
    }
    if let Some(Ok(resolved)) = resolve_connection(ir, unit, key) {
        let options = resolved_options(unit, key, resolved.datastore).unwrap_or_default();
        let original = if is_file_secret(unit, key) {
            None
        } else {
            unit.env
                .get(key)
                .and_then(|value| common::single_url(value))
        };
        let mut value_expr = match resolved.datastore.engine {
            DatastoreEngine::Redis => {
                redis_dsn_expr(ir, resolved.datastore, resolved.redis_index.unwrap_or(0))
            }
            DatastoreEngine::Mongodb | DatastoreEngine::Other => mongo_dsn_expr(
                ir,
                resolved.datastore,
                original.as_ref().and_then(|u| u.database),
            ),
            _ => database_dsn_expr(ir, resolved.datastore),
        };
        let default_query = if resolved.datastore.engine == DatastoreEngine::Postgres {
            "?sslmode=require"
        } else if matches!(
            resolved.datastore.engine,
            DatastoreEngine::Mongodb | DatastoreEngine::Other
        ) {
            "?tls=true&retryWrites=false"
        } else {
            ""
        };
        let query = if matches!(
            resolved.datastore.engine,
            DatastoreEngine::Mongodb | DatastoreEngine::Other
        ) && !options.query.is_empty()
        {
            merge_mongo_query(&options.query)
        } else if matches!(
            resolved.datastore.engine,
            DatastoreEngine::Mongodb | DatastoreEngine::Other
        ) {
            default_query.to_string()
        } else {
            options.query
        };
        if query != default_query {
            let suffix = format!("{default_query}\"");
            if let Some(prefix) = value_expr.strip_suffix(&suffix) {
                value_expr = format!("{prefix}{}\"", escape_template_literal(&query));
            }
        }
        // Preserve driver-specific schemes such as postgresql+psycopg2.
        if let Some(url) = original
            && url.scheme.contains('+')
            && !url.scheme.eq_ignore_ascii_case("mongodb+srv")
            && let Some((_, rest)) = value_expr.split_once("://")
        {
            value_expr = format!("\"{}://{rest}", escape_template_literal(url.scheme));
        }
        return SecretSpec {
            unit_idx,
            key: key.to_string(),
            value_expr,
            env_name,
            label,
            var_name: None,
        };
    }
    let var_name = secret_var_name(&unit.name, &env_name);
    SecretSpec {
        unit_idx,
        key: key.to_string(),
        value_expr: format!("var.{var_name}"),
        env_name,
        label,
        var_name: Some(var_name),
    }
}

fn database_dsn_expr(ir: &ProjectIR, datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    let identity = database_identity(ir, datastore);
    let username = escape_template_literal(&application_username(ir, datastore));
    let password = application_password(datastore);
    let postgres = datastore.engine == DatastoreEngine::Postgres;
    let database = identity
        .database
        .unwrap_or_else(|| if postgres { "postgres" } else { "mysql" }.to_string());
    let database = escape_template_literal(&database);
    if postgres {
        format!(
            "\"postgres://{username}:${{urlencode({password})}}@${{aws_db_instance.{label}.address}}:5432/{database}?sslmode=require\""
        )
    } else {
        format!(
            "\"mysql://{username}:${{urlencode({password})}}@${{aws_db_instance.{label}.address}}:3306/{database}\""
        )
    }
}

fn merge_mongo_query(query: &str) -> String {
    let mut parts: Vec<&str> = query.trim_start_matches('?').split('&').collect();
    let has = |parts: &[&str], name: &str| {
        parts.iter().any(|part| {
            part.split('=')
                .next()
                .is_some_and(|key| key.eq_ignore_ascii_case(name))
        })
    };
    if !has(&parts, "tls") {
        parts.push("tls=true");
    }
    if !has(&parts, "retryWrites") {
        parts.push("retryWrites=false");
    }
    format!("?{}", parts.join("&"))
}

fn mongo_dsn_expr(ir: &ProjectIR, datastore: &Datastore, database: Option<&str>) -> String {
    let label = tf_name(&datastore.name);
    let password = admin_password_var(ir, datastore);
    let database = escape_template_literal(database.unwrap_or(""));
    format!(
        "\"mongodb://dodeploy:${{urlencode(var.{password})}}@${{aws_docdb_cluster.{label}.endpoint}}:27017/{database}?tls=true&retryWrites=false\""
    )
}

pub(super) fn needs_database_ca(ir: &ProjectIR, unit: &ComputeUnit) -> bool {
    aws_secret_keys(ir, unit).into_iter().any(|key| {
        matches!(
            resolve_connection(ir, unit, key),
            Some(Ok(resolved))
                if resolved_options(unit, key, resolved.datastore)
                    .is_ok_and(|options| options.verifies_certificate)
        )
    })
}

fn redis_dsn_expr(ir: &ProjectIR, datastore: &Datastore, index: u16) -> String {
    let label = tf_name(&datastore.name);
    let password = admin_password_var(ir, datastore);
    format!(
        "\"rediss://:${{urlencode(var.{password})}}@${{aws_elasticache_replication_group.{label}.primary_endpoint_address}}:6379/{index}\""
    )
}

pub(super) fn stateful_section(ir: &ProjectIR) -> Result<String, String> {
    let stateful: Vec<&str> = ir
        .compute
        .iter()
        .filter(|unit| unit.kind == ComputeKind::Stateful)
        .map(|unit| unit.name.as_str())
        .collect();
    if stateful.is_empty() {
        return Ok(String::new());
    }
    let names = stateful
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "stateful service(s) {names}: EC2/ASG rendering is not yet supported by this renderer"
    ))
}

pub(super) fn ecs_service_section(ir: &ProjectIR) -> String {
    let units = fargate_unit_indices(ir);
    if units.is_empty() {
        return String::new();
    }
    let routes = public_routes(ir);
    let specs = secret_specs(ir);
    units
        .iter()
        .map(|&unit_idx| {
            let unit = &ir.compute[unit_idx];
            let label = tf_name(&unit.name);
            let unit_routes = routes
                .iter()
                .filter(|route| ir.compute[route.unit_idx].name == unit.name)
                .collect::<Vec<_>>();
            let mut load_balancer = String::new();
            for route in &unit_routes {
                let port = &ir.compute[route.unit_idx].ports[route.port_idx];
                load_balancer.push_str(&format!(
                    "\n  load_balancer {{\n    target_group_arn = aws_lb_target_group.{}.arn\n    container_name = {}\n    container_port = {}\n  }}",
                    route.target_label,
                    quote(&label),
                    port.container
                ));
            }
            let registry = if discovery_enabled(ir) {
                format!(
                    "\n  service_registries {{\n    registry_arn = aws_service_discovery_service.{label}.arn\n  }}"
                )
            } else {
                String::new()
            };
            let mut dependencies = vec![
                "aws_iam_role_policy_attachment.ecs_execution".to_string(),
                "aws_route_table_association.private_a".to_string(),
                "aws_route_table_association.private_b".to_string(),
            ];
            if specs.iter().any(|spec| spec.unit_idx == unit_idx) {
                dependencies.push("aws_iam_role_policy.ecs_secrets".to_string());
            }
            for spec in specs.iter().filter(|spec| spec.unit_idx == unit_idx) {
                unique_push(
                    &mut dependencies,
                    &format!("aws_secretsmanager_secret_version.{}", spec.label),
                );
            }
            let references = referenced_connections(ir, unit);
            for datastore in &ir.datastores {
                if references.iter().any(|(name, _)| name == &datastore.name) {
                    unique_push(&mut dependencies, &datastore_resource(datastore));
                    if !matches!(
                        datastore.engine,
                        DatastoreEngine::Postgres
                            | DatastoreEngine::Mysql
                            | DatastoreEngine::Redis
                    ) {
                        unique_push(
                            &mut dependencies,
                            &format!("aws_docdb_cluster_instance.{}", tf_name(&datastore.name)),
                        );
                    }
                }
            }
            if ingress_rules(ir)
                .iter()
                .any(|(from, _, _)| from == &format!("service_{label}"))
            {
                dependencies.push("aws_security_group_rule.ingress".to_string());
            }
            let desired_count = if ir.meta.budget == Budget::Production
                && unit.kind != ComputeKind::Cron
            {
                2
            } else {
                1
            };
            let mut out = format!(
                "resource \"aws_ecs_service\" \"{label}\" {{\n  name            = {}\n  cluster         = aws_ecs_cluster.main.id\n  task_definition = aws_ecs_task_definition.{label}.arn\n  desired_count   = {desired_count}\n  launch_type     = \"FARGATE\"\n  deployment_circuit_breaker {{\n    enable   = true\n    rollback = true\n  }}\n  depends_on = [{}]\n\n  network_configuration {{\n    subnets         = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n    security_groups = [aws_security_group.service_{label}.id]\n    assign_public_ip = false\n  }}\n",
                scoped_name(ir, &label, 255),
                dependencies.join(", ")
            );
            out.push_str(&load_balancer);
            out.push_str(&registry);
            out.push_str("\n}");
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
