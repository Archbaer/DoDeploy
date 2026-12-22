use super::*;

pub(super) fn ecs_cluster_section(ir: &ProjectIR) -> String {
    if fargate_unit_indices(ir).is_empty() {
        return String::new();
    }
    r#"data "aws_partition" "current" {}

resource "aws_iam_role" "ecs_execution" {
  name_prefix = "dodeploy-ecs-"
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
  role = aws_iam_role.ecs_execution.name
  policy_arn = "arn:${data.aws_partition.current.partition}:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy"
}

resource "aws_ecs_cluster" "main" {
  name = var.project_name
}"#
    .to_string()
}

pub(super) fn task_def_section(ir: &ProjectIR) -> String {
    let units = fargate_unit_indices(ir);
    if units.is_empty() {
        return String::new();
    }
    units
        .iter()
        .map(|&unit_idx| {
            let unit = &ir.compute[unit_idx];
            let label = tf_name(&unit.name);
            let size = fargate_size(unit);
            let port_mappings = if unit.ports.is_empty() {
                String::new()
            } else {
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
                format!("      portMappings = [{}]", items.join(", "))
            };
            let mut env_lines = Vec::new();
            for (key, value) in &unit.env {
                if unit.secrets.contains(key) {
                    continue;
                }
                env_lines.push(format!(
                    "        {{ name = {}, value = {} }},",
                    quote(key),
                    quote(value)
                ));
            }
            let env_vars = env_lines.join("\n");
            let environment = if env_vars.is_empty() {
                String::new()
            } else {
                format!("      environment = [\n{env_vars}\n      ]")
            };
            let mut command_parts = Vec::new();
            if let Some(entrypoint) = &unit.entrypoint {
                let quoted = entrypoint
                    .iter()
                    .map(|value| quote(value))
                    .collect::<Vec<_>>()
                    .join(", ");
                command_parts.push(format!("      entryPoint = [{quoted}]"));
            }
            if let Some(command) = &unit.command {
                let quoted = command
                    .iter()
                    .map(|value| quote(value))
                    .collect::<Vec<_>>()
                    .join(", ");
                command_parts.push(format!("      command    = [{quoted}]"));
            }
            let command_entry = command_parts.join("\n");
            let secret_todo = unit
                .secrets
                .iter()
                .map(|key| {
                    format!(
                        "# TODO(dodeploy): {} secret {}: create a Secrets Manager secret manually, add its ARN through container secrets name/valueFrom, and grant the ECS task execution role secretsmanager:GetSecretValue (and kms:Decrypt when required).",
                        json_string(&unit.name),
                        json_string(key)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut out = String::new();
            if !secret_todo.is_empty() {
                out.push_str(&secret_todo);
                out.push('\n');
            }
            out.push_str(&format!(
                "resource \"aws_ecs_task_definition\" \"{label}\" {{\n  family                   = {}\n  requires_compatibilities = [\"FARGATE\"]\n  network_mode             = \"awsvpc\"\n  execution_role_arn = aws_iam_role.ecs_execution.arn\n  cpu                      = \"{}\"\n  memory                   = \"{}\"\n  container_definitions    = jsonencode([\n    {{\n      name      = {}\n      image     = {}\n      essential = true\n",
                quote(&label),
                size.cpu,
                size.memory,
                quote(&label),
                unit_image(unit)
            ));
            if !command_entry.is_empty() {
                out.push_str(&command_entry);
                out.push('\n');
            }
            out.push_str(&port_mappings);
            out.push('\n');
            out.push_str(&environment);
            out.push_str("\n    }\n  ])\n}");
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n")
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
            let registry = if ir.network.service_discovery {
                format!(
                    "\n  service_registries {{\n    registry_arn = aws_service_discovery_service.{label}.arn\n  }}"
                )
            } else {
                String::new()
            };
            let listeners = unit_routes
                .iter()
                .map(|route| format!(", aws_lb_listener.{}", route.label))
                .collect::<String>();
            let mut out = format!(
                "resource \"aws_ecs_service\" \"{label}\" {{\n  name            = {}\n  cluster         = aws_ecs_cluster.main.id\n  task_definition = aws_ecs_task_definition.{label}.arn\n  desired_count   = 1\n  launch_type     = \"FARGATE\"\n  depends_on = [aws_iam_role_policy_attachment.ecs_execution, aws_route_table_association.private_a, aws_route_table_association.private_b{listeners}]\n\n  network_configuration {{\n    subnets         = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n    security_groups = [aws_security_group.service_{label}.id]\n    assign_public_ip = false\n  }}\n",
                quote(&label)
            );
            out.push_str(&load_balancer);
            out.push_str(&registry);
            out.push_str("\n}");
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
