use super::*;

pub(super) fn apprunner_section(ir: &ProjectIR) -> String {
    let units = apprunner_unit_indices(ir);
    if units.is_empty() {
        return String::new();
    }
    let partition_data_source = if fargate_unit_indices(ir).is_empty() {
        "data \"aws_partition\" \"current\" {}\n\n"
    } else {
        ""
    };
    let specs = secret_specs(ir);
    let mut secret_roles = String::new();
    let services = units
        .iter()
        .map(|&unit_idx| {
            let unit = &ir.compute[unit_idx];
            let label = tf_name(&unit.name);
            let port = apprunner_port(unit);
            let repo_type = if unit
                .image
                .as_deref()
                .is_some_and(|image| image.starts_with("public.ecr.aws"))
            {
                "ECR_PUBLIC"
            } else {
                "ECR"
            };
            let env_vars = unit
                .env
                .iter()
                .filter(|(key, value)| {
                    !is_aws_secret(ir, unit, key, value)
                })
                .map(|(key, value)| {
                    format!(
                        "{} = {}",
                        quote(key),
                        translate_env(ir, unit, key, value).hcl()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let own: Vec<&SecretSpec> = specs
                .iter()
                .filter(|spec| spec.unit_idx == unit_idx)
                .collect();
            let secret_todo = unit
                .secrets
                .iter()
                .filter(|key| !injectable_runtime_secret(unit, key))
                .map(|key| {
                    format!(
                        "# TODO(dodeploy): {} secret {}: value intentionally omitted; store it in Secrets Manager and wire it via runtime_environment_secrets",
                        json_string(&unit.name),
                        json_string(key)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let auth_block = if repo_type == "ECR" {
                "    authentication_configuration {\n      access_role_arn = aws_iam_role.apprunner_ecr.arn\n    }\n"
            } else {
                ""
            };
            let mut out = String::new();
            if !secret_todo.is_empty() {
                out.push_str(&secret_todo);
                out.push('\n');
            }
            out.push_str(&format!(
                "resource \"aws_apprunner_service\" \"{label}\" {{\n  service_name = {}\n  source_configuration {{\n{auth_block}    image_repository {{\n      image_identifier      = {}\n      image_repository_type = {}\n      image_configuration {{\n        port = \"{port}\"",
                scoped_name(ir, &label, 40),
                unit_image(unit),
                quote(repo_type)
            ));
            if !env_vars.is_empty() {
                out.push_str(&format!(
                    "\n        runtime_environment_variables = {{ {env_vars} }}"
                ));
            }
            if !own.is_empty() {
                let secrets = own
                    .iter()
                    .map(|spec| {
                        format!(
                            "{} = aws_secretsmanager_secret.{}.arn",
                            quote(&spec.env_name),
                            spec.label
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!(
                    "\n        runtime_environment_secrets = {{ {secrets} }}"
                ));
            }
            if let Some(command) = &unit.command
                && !command.is_empty()
            {
                out.push_str(&format!(
                    "\n        start_command = {}",
                    quote(&command.join(" "))
                ));
            }
            out.push_str("\n      }\n    }\n  }\n");
            let mut dependencies = Vec::new();
            if apprunner_needs_vpc(ir, unit) {
                if ingress_rules(ir)
                    .iter()
                    .any(|(from, _, _)| from == &format!("service_{label}"))
                {
                    dependencies.push("aws_security_group_rule.ingress".to_string());
                }
                for datastore in &ir.datastores {
                    if referenced_connections(ir, unit)
                        .iter()
                        .any(|(name, _)| name == &datastore.name)
                    {
                        unique_push(&mut dependencies, &datastore_resource(datastore));
                    }
                }
                out.push_str(&format!(
                    "  network_configuration {{\n    egress_configuration {{\n      egress_type       = \"VPC\"\n      vpc_connector_arn = aws_apprunner_vpc_connector.{label}.arn\n    }}\n  }}\n"
                ));
            }
            if ir.meta.budget == Budget::Production {
                out.push_str(
                    "  auto_scaling_configuration_arn = aws_apprunner_auto_scaling_configuration_version.main.arn\n",
                );
            }
            if !own.is_empty() {
                dependencies.push(format!(
                    "aws_iam_role_policy.apprunner_secrets_{label}"
                ));
                dependencies.extend(own.iter().map(|spec| {
                    format!("aws_secretsmanager_secret_version.{}", spec.label)
                }));
                out.push_str(&format!(
                    "  instance_configuration {{\n    instance_role_arn = aws_iam_role.apprunner_secrets_{label}.arn\n  }}\n"
                ));
                let resources = own
                    .iter()
                    .map(|spec| {
                        format!("        aws_secretsmanager_secret.{}.arn", spec.label)
                    })
                    .collect::<Vec<_>>()
                    .join(",\n");
                secret_roles.push_str(&format!(
                    r#"resource "aws_iam_role" "apprunner_secrets_{label}" {{
  name = {role}
  assume_role_policy = jsonencode({{
    Version = "2012-10-17"
    Statement = [{{
      Effect    = "Allow"
      Principal = {{ Service = "tasks.apprunner.amazonaws.com" }}
      Action    = "sts:AssumeRole"
    }}]
  }})
}}

resource "aws_iam_role_policy" "apprunner_secrets_{label}" {{
  name = {policy}
  role = aws_iam_role.apprunner_secrets_{label}.name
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
                    role = scoped_name(ir, &format!("apprunner-secrets-{label}"), 64),
                    policy = scoped_name(ir, &format!("apprunner-secrets-{label}"), 128),
                ));
            }
            if !dependencies.is_empty() {
                out.push_str(&format!("  depends_on = [{}]\n", dependencies.join(", ")));
            }
            out.push('}');
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut out = String::from(partition_data_source);
    out.push_str("resource \"aws_iam_role\" \"apprunner_ecr\" {\n  name = ");
    out.push_str(&scoped_name(ir, "apprunner-ecr", 64));
    out.push_str(
        r#"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Principal = { Service = "build.apprunner.amazonaws.com" }
      Action = "sts:AssumeRole"
    }]
  })
}

"#,
    );
    out.push_str(
        r#"resource "aws_iam_role_policy_attachment" "apprunner_ecr" {
  role       = aws_iam_role.apprunner_ecr.name
  policy_arn = "arn:${data.aws_partition.current.partition}:iam::aws:policy/service-role/AWSAppRunnerServicePolicyForECRAccess"
}

"#,
    );
    if ir.meta.budget == Budget::Production {
        out.push_str(&format!(
            "resource \"aws_apprunner_auto_scaling_configuration_version\" \"main\" {{\n  auto_scaling_configuration_name = {}\n  min_size                        = 2\n  max_size                        = 25\n  max_concurrency                 = 100\n}}\n\n",
            scoped_name(ir, "apprunner", 32)
        ));
    }
    out.push_str(&secret_roles);
    for &index in &units {
        let unit = &ir.compute[index];
        if apprunner_needs_vpc(ir, unit) {
            let label = tf_name(&unit.name);
            out.push_str(&format!(
                "resource \"aws_apprunner_vpc_connector\" \"{label}\" {{\n  vpc_connector_name = {}\n  subnets            = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n  security_groups    = [aws_security_group.service_{label}.id]\n  depends_on         = [aws_route_table_association.private_a, aws_route_table_association.private_b]\n}}\n\n",
                scoped_name(ir, &format!("{label}-vpc"), 32)
            ));
        }
    }
    out.push_str(&services);
    out
}
