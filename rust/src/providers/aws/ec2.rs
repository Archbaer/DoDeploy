use super::*;

pub(super) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn docker_name(name: &str) -> String {
    let mut out = String::new();
    for unit in name.encode_utf16() {
        match char::from_u32(unit as u32) {
            Some(ch) if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') => {
                out.push(ch);
            }
            _ => out.push('-'),
        }
    }
    out
}

pub(super) fn ec2_box_section(ir: &ProjectIR) -> String {
    let units = ec2_unit_indices(ir);
    if units.is_empty() {
        return String::new();
    }
    let mut ingress_keys: Vec<(u16, &'static str)> = Vec::new();
    let mut ingress_items: Vec<(u16, &'static str)> = Vec::new();
    for &unit_idx in &units {
        let unit = &ir.compute[unit_idx];
        for port in unit.ports.iter().filter(|port| port.public) {
            let host = port.host.unwrap_or(port.container);
            let protocol = protocol_str(port.protocol);
            let key = (host, protocol);
            if !ingress_keys.contains(&key) {
                ingress_keys.push(key);
                ingress_items.push(key);
            }
        }
    }
    let ingress = ingress_items
        .iter()
        .map(|(host, protocol)| {
            format!(
                "  ingress {{\n    from_port = {host}\n    to_port = {host}\n    protocol = {}\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}",
                quote(protocol)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let secrets = ec2_secrets(ir);
    let mut published_host_ports: Vec<u16> = Vec::new();
    let runs = units
        .iter()
        .map(|&unit_idx| {
            let unit = &ir.compute[unit_idx];
            let ports = unit
                .ports
                .iter()
                .filter(|port| port.public)
                .filter_map(|port| {
                    let host = port.host.unwrap_or(port.container);
                    if published_host_ports.contains(&host) {
                        return None;
                    }
                    published_host_ports.push(host);
                    Some(format!("-p {host}:{}", port.container))
                })
                .collect::<Vec<_>>()
                .join(" ");
            let mut env_parts = Vec::new();
            for (key, value) in &unit.env {
                if is_aws_secret(ir, unit, key, value) {
                    continue;
                }
                env_parts.push(format!(
                    "-e {}",
                    translate_env(ir, unit, key, value).shell(key)
                ));
            }
            let (env_parts, launch) = wrap_run(ir, unit_idx, &secrets, env_parts);
            let env = env_parts.join(" ");
            let secret_todo = unit
                .secrets
                .iter()
                .filter(|key| !injectable_runtime_secret(unit, key))
                .map(|key| {
                    format!(
                        "# TODO(dodeploy): {} secret {}: value intentionally omitted; provision it on the host and pass it with -e {} (no value) or docker --env-file",
                        template_json_string(&unit.name),
                        template_json_string(key),
                        secret_key_token(key)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let image = if needs_ecr(unit) {
                let label = tf_name(&unit.name);
                let reference = ecr_image_reference(unit.image.as_deref());
                shell_quote(&format!(
                    "${{aws_ecr_repository.{label}.repository_url}}{reference}"
                ))
            } else {
                shell_quote(&escape_template_markers(
                    unit.image.as_deref().unwrap_or_default(),
                ))
            };
            let name = docker_name(&unit.name);
            let entrypoint = if let Some(entrypoint) = &unit.entrypoint {
                let first = entrypoint.first().map(String::as_str).unwrap_or("");
                format!(
                    " --entrypoint {}",
                    shell_quote(&escape_template_markers(first))
                )
            } else {
                String::new()
            };
            let mut arg_parts: Vec<&str> = Vec::new();
            if let Some(entrypoint) = &unit.entrypoint
                && entrypoint.len() > 1
            {
                arg_parts.extend(entrypoint[1..].iter().map(String::as_str));
            }
            if let Some(command) = &unit.command {
                arg_parts.extend(command.iter().map(String::as_str));
            }
            let args = arg_parts
                .iter()
                .map(|value| shell_quote(&escape_template_markers(value)))
                .collect::<Vec<_>>()
                .join(" ");
            let mut line = String::new();
            if !secret_todo.is_empty() {
                line.push_str(&secret_todo);
                line.push('\n');
            }
            let command_start = line.len();
            line.push_str("docker run -d --restart unless-stopped --name ");
            line.push_str(&name);
            if uses_ec2_network(ir) {
                line.push_str(&format!(
                    " --network dodeploy --network-alias {}",
                    shell_quote(&ec2_address(unit))
                ));
            }
            line.push_str(&entrypoint);
            line.push(' ');
            line.push_str(&ports);
            if !env.is_empty() {
                line.push(' ');
                line.push_str(&env);
            }
            line.push(' ');
            line.push_str(&image);
            if !args.is_empty() {
                line.push(' ');
                line.push_str(&args);
            }
            if let Some(launch) = launch {
                let command = line.split_off(command_start);
                line.push_str(&launch.finish(&command));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = String::from(
        r#"data "aws_ami" "al2023" {
  most_recent = true
  owners      = ["amazon"]
  filter {
    name   = "name"
    values = ["al2023-ami-2023.*-x86_64"]
  }
}

"#,
    );
    out.push_str(&format!(
        "resource \"aws_security_group\" \"ec2_box\" {{\n  name   = {}\n  vpc_id = aws_vpc.main.id\n{ingress}\n  egress {{\n    from_port   = 0\n    to_port     = 0\n    protocol    = \"-1\"\n    cidr_blocks = [var.vpc_cidr]\n  }}\n  egress {{\n    from_port   = 80\n    to_port     = 80\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n  egress {{\n    from_port   = 443\n    to_port     = 443\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n  egress {{\n    from_port   = 53\n    to_port     = 53\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n  egress {{\n    from_port   = 53\n    to_port     = 53\n    protocol    = \"udp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}{}\n}}\n\n",
        scoped_name(ir, "ec2-box", 255),
        egress_blocks(ir, "ec2_box")
    ));
    let registries = ec2_registries(ir);
    let mut login = String::new();
    if !registries.repositories.is_empty() {
        if fargate_unit_indices(ir).is_empty() && apprunner_unit_indices(ir).is_empty() {
            out.push_str("data \"aws_partition\" \"current\" {}\n\n");
        }
        if ec2_unit_indices(ir)
            .into_iter()
            .any(|index| needs_ecr(&ir.compute[index]))
        {
            out.push_str("data \"aws_caller_identity\" \"ec2_ecr\" {}\n\n");
        }
        let resources = registries
            .repositories
            .iter()
            .map(|resource| format!("          {resource}"))
            .collect::<Vec<_>>()
            .join(",\n");
        out.push_str(&format!(
            r#"resource "aws_iam_role" "ec2_ecr" {{
  name = {role}
  assume_role_policy = jsonencode({{
    Version = "2012-10-17"
    Statement = [{{
      Effect    = "Allow"
      Principal = {{ Service = "ec2.amazonaws.com" }}
      Action    = "sts:AssumeRole"
    }}]
  }})
}}

resource "aws_iam_role_policy" "ec2_ecr" {{
  name = {policy}
  role = aws_iam_role.ec2_ecr.name
  policy = jsonencode({{
    Version = "2012-10-17"
    Statement = [
      {{
        Effect   = "Allow"
        Action   = ["ecr:GetAuthorizationToken"]
        Resource = "*"
      }},
      {{
        Effect = "Allow"
        Action = [
          "ecr:BatchCheckLayerAvailability",
          "ecr:BatchGetImage",
          "ecr:GetDownloadUrlForLayer"
        ]
        Resource = [
{resources}
        ]
      }}
    ]
  }})
}}

resource "aws_iam_instance_profile" "ec2_ecr" {{
  name = {profile}
  role = aws_iam_role.ec2_ecr.name
}}

"#,
            role = scoped_name(ir, "ec2-ecr", 64),
            policy = scoped_name(ir, "ec2-ecr", 128),
            profile = scoped_name(ir, "ec2-ecr", 128),
        ));

        login.push_str(
            "if ! command -v aws >/dev/null 2>&1; then\n  dnf install -y awscli-2 || exit 1\nfi\n",
        );
        for (host, region) in &registries.logins {
            login.push_str(&format!(
                "ecr_login=0\nfor attempt in 1 2 3 4 5 6; do\n  if aws ecr get-login-password --region {region} | docker login --username AWS --password-stdin {host}; then\n    ecr_login=1\n    break\n  fi\n  sleep 10\ndone\nif [ \"$ecr_login\" -ne 1 ]; then\n  echo 'ECR login failed' >&2\n  exit 1\nfi\n"
            ));
        }
    }

    out.push_str(&iam_section(
        ir,
        &secrets,
        !registries.repositories.is_empty(),
    ));
    if !secrets.is_empty() {
        login.push_str(FETCH_SCRIPT);
    }

    let mut dependencies: Vec<String> = Vec::new();
    if !secrets.is_empty() {
        dependencies.push("aws_iam_role_policy.ec2_secrets".to_string());
        for spec in &secrets {
            unique_push(
                &mut dependencies,
                &format!("aws_secretsmanager_secret_version.{}", spec.label),
            );
        }
    }
    if !registries.repositories.is_empty() {
        dependencies.push("aws_iam_role_policy.ec2_ecr".to_string());
    }
    let mut needs_rules = false;
    for index in ec2_unit_indices(ir) {
        let unit = &ir.compute[index];
        for (target, _) in referenced_connections(ir, unit) {
            if let Some(datastore) = ir.datastores.iter().find(|item| item.name == target) {
                unique_push(&mut dependencies, &datastore_resource(datastore));
                if matches!(
                    datastore.engine,
                    DatastoreEngine::Mongodb | DatastoreEngine::Other
                ) {
                    unique_push(
                        &mut dependencies,
                        &format!("aws_docdb_cluster_instance.{}", tf_name(&datastore.name)),
                    );
                }
            }
        }
        let source = format!("service_{}", tf_name(&unit.name));
        if ingress_rules(ir).iter().any(|(from, _, _)| from == &source) {
            needs_rules = true;
        }
    }
    if needs_rules {
        dependencies.push("aws_security_group_rule.ingress".to_string());
    }

    out.push_str(
        "resource \"aws_instance\" \"box\" {\n  ami                         = data.aws_ami.al2023.id\n  instance_type               = \"t3.small\"\n  subnet_id                   = aws_subnet.public_a.id\n  vpc_security_group_ids      = [aws_security_group.ec2_box.id]\n  associate_public_ip_address = true\n",
    );
    if !registries.repositories.is_empty() {
        out.push_str("  iam_instance_profile        = aws_iam_instance_profile.ec2_ecr.name\n");
    } else if !secrets.is_empty() {
        out.push_str("  iam_instance_profile        = aws_iam_instance_profile.ec2_secrets.name\n");
    }
    if !dependencies.is_empty() {
        out.push_str(&format!(
            "  depends_on                  = [{}]\n",
            dependencies.join(", ")
        ));
    }
    out.push_str(
        r#"  user_data                   = <<-EOF
#!/bin/bash
dnf install -y docker
systemctl enable --now docker
"#,
    );
    out.push_str(&login);
    if uses_ec2_network(ir) {
        out.push_str(
            "docker network inspect dodeploy >/dev/null 2>&1 || docker network create --driver bridge dodeploy || exit 1\n",
        );
    }
    out.push_str(&runs);
    out.push_str(
        r#"
EOF
  tags = { Project = var.project_name }
}"#,
    );
    out
}

#[derive(Default)]
struct Ec2Registries {
    repositories: Vec<String>,
    logins: Vec<(String, String)>,
}

fn ec2_registries(ir: &ProjectIR) -> Ec2Registries {
    let mut result = Ec2Registries::default();
    for index in ec2_unit_indices(ir) {
        let unit = &ir.compute[index];
        if needs_ecr(unit) {
            let label = tf_name(&unit.name);
            unique_push(
                &mut result.repositories,
                &format!("aws_ecr_repository.{label}.arn"),
            );
            let login = (
                "\"${data.aws_caller_identity.ec2_ecr.account_id}.dkr.ecr.${var.region}.${data.aws_partition.current.dns_suffix}\"".to_string(),
                "\"${var.region}\"".to_string(),
            );
            if !result.logins.contains(&login) {
                result.logins.push(login);
            }
        } else if let Some(image) = &unit.image
            && let Some((host, path)) = image.split_once('/')
        {
            let parts: Vec<&str> = host.split('.').collect();
            if parts.len() >= 6
                && parts[0].len() == 12
                && parts[0].bytes().all(|ch| ch.is_ascii_digit())
                && parts[1] == "dkr"
                && parts[2] == "ecr"
                && !parts[3].is_empty()
                && parts[3]
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
                && (parts[4..] == ["amazonaws", "com"] || parts[4..] == ["amazonaws", "com", "cn"])
            {
                let repository = path.split('@').next().unwrap_or(path);
                let repository = repository.split(':').next().unwrap_or(repository);
                if repository.is_empty()
                    || !repository.bytes().all(|ch| {
                        ch.is_ascii_alphanumeric() || matches!(ch, b'/' | b'_' | b'-' | b'.')
                    })
                {
                    continue;
                }
                let arn = format!(
                    "\"arn:${{data.aws_partition.current.partition}}:ecr:{}:{}:repository/{}\"",
                    parts[3], parts[0], repository
                );
                unique_push(&mut result.repositories, &arn);
                let login = (shell_quote(host), shell_quote(parts[3]));
                if !result.logins.contains(&login) {
                    result.logins.push(login);
                }
            }
        }
    }
    result
}
