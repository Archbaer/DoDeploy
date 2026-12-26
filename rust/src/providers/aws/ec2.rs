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
                if unit.secrets.contains(key)
                    || crate::topology::secret_file_base(key, value).is_some()
                {
                    continue;
                }
                let entry = escape_template_markers(&format!("{key}={value}"));
                env_parts.push(format!("-e {}", shell_quote(&entry)));
            }
            let env = env_parts.join(" ");
            let secret_todo = unit
                .secrets
                .iter()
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
                let tag = image_tag(unit.image.as_deref());
                shell_quote(&format!("${{aws_ecr_repository.{label}.repository_url}}:{tag}"))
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
            line.push_str("docker run -d --restart unless-stopped --name ");
            line.push_str(&name);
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
        "resource \"aws_security_group\" \"ec2_box\" {{\n  name   = {}\n  vpc_id = aws_vpc.main.id\n{ingress}\n  egress {{\n    from_port   = 0\n    to_port     = 0\n    protocol    = \"-1\"\n    cidr_blocks = [var.vpc_cidr]\n  }}\n  egress {{\n    from_port   = 80\n    to_port     = 80\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n  egress {{\n    from_port   = 443\n    to_port     = 443\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n  egress {{\n    from_port   = 53\n    to_port     = 53\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n  egress {{\n    from_port   = 53\n    to_port     = 53\n    protocol    = \"udp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n}}\n\n",
        scoped_name(ir, "ec2-box", 255)
    ));
    out.push_str(
        r#"resource "aws_instance" "box" {
  ami                         = data.aws_ami.al2023.id
  instance_type               = "t3.small"
  subnet_id                   = aws_subnet.public_a.id
  vpc_security_group_ids      = [aws_security_group.ec2_box.id]
  associate_public_ip_address = true
  user_data                   = <<-EOF
#!/bin/bash
dnf install -y docker
systemctl enable --now docker
"#,
    );
    out.push_str(&runs);
    out.push_str(
        r#"
EOF
  tags = { Project = var.project_name }
}"#,
    );
    out
}
