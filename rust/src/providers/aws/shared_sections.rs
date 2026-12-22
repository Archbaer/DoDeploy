use super::*;

pub(super) fn providers_tf() -> String {
    let mut out = format!("{HEADER}\n");
    out.push_str(
        r#"terraform {
  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 5.0"
    }
  }
}

provider "aws" {
  region = var.region
}
"#,
    );
    out
}

pub(super) fn variables_tf(ir: &ProjectIR, include_builders: bool) -> String {
    let mut out = format!("{HEADER}\n");
    out.push_str("variable \"project_name\" {\n  type    = string\n  default = ");
    out.push_str(&quote(&ir.meta.name));
    out.push_str("\n}\n\nvariable \"region\" {\n  type    = string\n  default = ");
    out.push_str(&quote(&ir.meta.region));
    out.push_str("\n}\n\n");
    out.push_str(
        r#"variable "vpc_cidr" {
  type    = string
  default = "10.0.0.0/16"
}

variable "db_password" {
  type        = string
  sensitive   = true
  description = "Master password for managed databases — set via TF_VAR_db_password or a secrets backend"
}

"#,
    );
    if !include_builders {
        return out;
    }
    let builders = ir
        .compute
        .iter()
        .filter(|unit| unit.image.is_none())
        .map(|unit| {
            let label = tf_name(&unit.name);
            let description = if let Some(context) = &unit.build_context {
                format!(
                    "Full image URI for {} (build from {} and push to ECR)",
                    unit.name, context
                )
            } else {
                format!(
                    "Full image URI for {} — push to ECR and set via TF_VAR_{}_image",
                    unit.name, label
                )
            };
            format!(
                "variable \"{label}_image\" {{\n  type        = string\n  description = {}\n}}\n",
                quote(&description)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    out.push_str(&builders);
    out
}

pub(super) fn vpc_section() -> String {
    r#"resource "aws_vpc" "main" {
  cidr_block           = var.vpc_cidr
  enable_dns_support   = true
  enable_dns_hostnames = true
  tags                 = { Project = var.project_name }
}

resource "aws_internet_gateway" "main" {
  vpc_id = aws_vpc.main.id
}

data "aws_availability_zones" "available" {
  state = "available"
}

resource "aws_subnet" "public_a" {
  vpc_id                  = aws_vpc.main.id
  cidr_block              = cidrsubnet(var.vpc_cidr, 8, 1)
  availability_zone       = data.aws_availability_zones.available.names[0]
  map_public_ip_on_launch = true
}

resource "aws_subnet" "public_b" {
  vpc_id                  = aws_vpc.main.id
  cidr_block              = cidrsubnet(var.vpc_cidr, 8, 2)
  availability_zone       = data.aws_availability_zones.available.names[1]
  map_public_ip_on_launch = true
}

resource "aws_subnet" "private_a" {
  vpc_id            = aws_vpc.main.id
  cidr_block        = cidrsubnet(var.vpc_cidr, 8, 11)
  availability_zone = data.aws_availability_zones.available.names[0]
}

resource "aws_subnet" "private_b" {
  vpc_id            = aws_vpc.main.id
  cidr_block        = cidrsubnet(var.vpc_cidr, 8, 12)
  availability_zone = data.aws_availability_zones.available.names[1]
}"#
    .to_string()
}

pub(super) fn routing_section() -> String {
    let mut out = String::from(
        r#"resource "aws_route_table" "public" {
  vpc_id = aws_vpc.main.id
  route {
    cidr_block = "0.0.0.0/0"
    gateway_id = aws_internet_gateway.main.id
  }
}

# NAT gateway incurs hourly and data processing charges, plus cross-AZ transfer for private_b.
# One gateway minimizes baseline cost; use one per AZ when availability requires it.
resource "aws_eip" "nat" {
  domain = "vpc"
}

resource "aws_nat_gateway" "main" {
  allocation_id = aws_eip.nat.id
  subnet_id = aws_subnet.public_a.id
  depends_on = [aws_internet_gateway.main]
}

resource "aws_route_table" "private" {
  vpc_id = aws_vpc.main.id
  route {
    cidr_block = "0.0.0.0/0"
    nat_gateway_id = aws_nat_gateway.main.id
  }
}

"#,
    );
    let associations = ["public_a", "public_b", "private_a", "private_b"]
        .iter()
        .map(|subnet| {
            let table = if subnet.starts_with("public") {
                "public"
            } else {
                "private"
            };
            format!(
                "resource \"aws_route_table_association\" \"{subnet}\" {{\n  subnet_id = aws_subnet.{subnet}.id\n  route_table_id = aws_route_table.{table}.id\n}}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    out.push_str(&associations);
    out
}

pub(super) fn alb_section(ir: &ProjectIR) -> String {
    let routes = public_routes(ir);
    if routes.is_empty() {
        return String::new();
    }
    let meta_name = tf_name(&ir.meta.name);
    let mut ingress = String::new();
    for route in &routes {
        let port = &ir.compute[route.unit_idx].ports[route.port_idx];
        let host = port.host.unwrap_or(port.container);
        ingress.push_str(&format!(
            "\n  ingress {{\n    from_port = {host}\n    to_port = {host}\n    protocol = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}"
        ));
    }
    let mut out = String::from(
        "# Public web TCP ports are assumed to serve HTTP; verify application protocol before applying.\n",
    );
    out.push_str(&format!(
        "resource \"aws_security_group\" \"alb\" {{\n  name = \"{meta_name}-alb\"\n  vpc_id = aws_vpc.main.id\n"
    ));
    out.push_str(&ingress);
    out.push_str(
        "\n  egress {\n    from_port = 0\n    to_port = 0\n    protocol = \"-1\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }\n}\n\n",
    );
    out.push_str(&format!(
        "resource \"aws_lb\" \"main\" {{\n  name               = \"{meta_name}-alb\"\n  load_balancer_type = \"application\"\n  security_groups   = [aws_security_group.alb.id]\n  subnets            = [aws_subnet.public_a.id, aws_subnet.public_b.id]\n  depends_on         = [aws_route_table_association.public_a, aws_route_table_association.public_b]\n}}\n\n"
    ));
    let blocks = routes
        .iter()
        .map(|route| {
            let port = &ir.compute[route.unit_idx].ports[route.port_idx];
            let host = port.host.unwrap_or(port.container);
            format!(
                "resource \"aws_lb_target_group\" \"{}\" {{\n  name_prefix = \"dd-\"\n  port = {}\n  protocol = \"HTTP\"\n  vpc_id = aws_vpc.main.id\n  target_type = \"ip\"\n}}\n\nresource \"aws_lb_listener\" \"{}\" {{\n  load_balancer_arn = aws_lb.main.arn\n  port = {}\n  protocol = \"HTTP\"\n  default_action {{\n    type = \"forward\"\n    target_group_arn = aws_lb_target_group.{}.arn\n  }}\n}}",
                route.target_label, port.container, route.label, host, route.target_label
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    out.push_str(&blocks);
    out
}

pub(super) fn sg_section(ir: &ProjectIR) -> String {
    let mut names = Vec::new();
    for unit in &ir.compute {
        unique_push(&mut names, &unit.name);
    }
    for datastore in &ir.datastores {
        unique_push(&mut names, &datastore.name);
    }
    for rule in &ir.network.security_group_rules {
        unique_push(&mut names, &rule.from);
        unique_push(&mut names, &rule.to);
    }
    let groups = names
        .iter()
        .map(|name| {
            let label = tf_name(name);
            format!(
                "resource \"aws_security_group\" \"service_{label}\" {{\n  name_prefix = {}\n  vpc_id = aws_vpc.main.id\n  egress {{\n    from_port = 0\n    to_port = 0\n    protocol = \"-1\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n}}",
                quote(&format!("service_{label}-"))
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut ingress: Vec<(String, String, u16)> = Vec::new();
    for route in public_routes(ir) {
        let unit = &ir.compute[route.unit_idx];
        let port = &unit.ports[route.port_idx];
        ingress.push((
            "alb".to_string(),
            format!("service_{}", tf_name(&unit.name)),
            port.container,
        ));
    }
    for rule in &ir.network.security_group_rules {
        ingress.push((
            format!("service_{}", tf_name(&rule.from)),
            format!("service_{}", tf_name(&rule.to)),
            rule.port,
        ));
    }
    let mut keys = Vec::new();
    let mut unique_ingress = Vec::new();
    for rule in ingress {
        let key = format!("{}|{}|{}", rule.0, rule.1, rule.2);
        if !keys.contains(&key) {
            keys.push(key);
            unique_ingress.push(rule);
        }
    }
    let ingress_blocks = unique_ingress
        .iter()
        .enumerate()
        .map(|(index, (from, to, port))| {
            format!(
                "resource \"aws_security_group_rule\" \"ingress_{index}\" {{\n  type = \"ingress\"\n  from_port = {port}\n  to_port = {port}\n  protocol = \"tcp\"\n  source_security_group_id = aws_security_group.{from}.id\n  security_group_id = aws_security_group.{to}.id\n}}"
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{groups}\n\n{ingress_blocks}")
}

pub(super) fn discovery_section(ir: &ProjectIR) -> String {
    if !ir.network.service_discovery {
        return String::new();
    }
    let services = ir
        .compute
        .iter()
        .map(|unit| {
            let label = tf_name(&unit.name);
            format!(
                "resource \"aws_service_discovery_service\" \"{label}\" {{\n  name         = {}\n  dns_config {{\n    namespace_id = aws_service_discovery_private_dns_namespace.main.id\n    routing_policy = \"MULTIVALUE\"\n    dns_records {{\n      ttl = 10\n      type = \"A\"\n    }}\n  }}\n  health_check_custom_config {{\n    failure_threshold = 1\n  }}\n}}",
                quote(&label)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!(
        "resource \"aws_service_discovery_private_dns_namespace\" \"main\" {{\n  name = \"{}.local\"\n  vpc = aws_vpc.main.id\n}}\n\n{services}",
        tf_name(&ir.meta.name)
    )
}
