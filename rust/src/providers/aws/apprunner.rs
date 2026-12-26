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
    let services = units
        .iter()
        .map(|&unit_idx| {
            let unit = &ir.compute[unit_idx];
            let label = tf_name(&unit.name);
            let port = unit
                .ports
                .iter()
                .find(|port| port.public && port.protocol == Protocol::Tcp)
                .or_else(|| unit.ports.first())
                .map(|port| port.container)
                .unwrap_or(8080);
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
                    !unit.secrets.contains(key)
                        && crate::topology::secret_file_base(key, value).is_none()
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
            let secret_todo = unit
                .secrets
                .iter()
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
            if let Some(command) = &unit.command
                && !command.is_empty()
            {
                out.push_str(&format!(
                    "\n        start_command = {}",
                    quote(&command.join(" "))
                ));
            }
            out.push_str("\n      }\n    }\n  }\n");
            if ir.meta.budget == Budget::Production {
                out.push_str(
                    "  auto_scaling_configuration_arn = aws_apprunner_auto_scaling_configuration_version.main.arn\n",
                );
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
    out.push_str(&services);
    out
}
