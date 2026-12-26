use super::*;

pub(super) fn providers_tf(ir: &ProjectIR) -> String {
    let mut out = format!("{HEADER}\n");
    out.push_str(
        r#"terraform {
  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 5.0"
    }
    random = {
      source  = "hashicorp/random"
      version = "~> 3.0"
    }
  }
"#,
    );
    if ir.meta.budget == Budget::Production {
        out.push_str(
            r#"
  # Partial S3 backend — supply bucket, key, and region via -backend-config or backend.hcl.
  backend "s3" {}
"#,
        );
    }
    out.push_str(
        r#"}
provider "aws" {
  region = var.region
}
"#,
    );
    out
}

pub(super) fn variables_tf(ir: &ProjectIR, include_derived: bool) -> String {
    let mut out = format!("{HEADER}\n");
    out.push_str("variable \"project_name\" {\n  type    = string\n  default = ");
    out.push_str(&quote(&ir.meta.name));
    out.push_str(
        r#"
}

variable "environment" {
  type        = string
  default     = "dev"
  description = "Deployment environment suffix (1-8 lowercase letters, digits, or hyphens)"
  validation {
    condition     = length(var.environment) >= 1 && length(var.environment) <= 8 && can(regex("^[a-z0-9]+(-[a-z0-9]+)*$", var.environment))
    error_message = "environment must be 1-8 lowercase letters, digits, or single hyphens, and must not begin or end with a hyphen."
  }
}

variable "region" {
  type    = string
  default = "#,
    );
    out.push_str(&quote(&ir.meta.region));
    out.push_str(
        r#"
}

variable "vpc_cidr" {
  type    = string
  default = "10.0.0.0/16"
}

variable "certificate_arn" {
  type        = string
  default     = null
  description = "ACM certificate ARN; when set the ALB serves HTTPS on 443 and redirects HTTP 80, otherwise HTTP listeners use the Compose host ports"
}

variable "db_password" {
  type        = string
  sensitive   = true
  description = "Master password for managed databases — set via TF_VAR_db_password or a secrets backend"
}

variable "redis_password" {
  type        = string
  sensitive   = true
  description = "ElastiCache Redis AUTH token (16-128 printable characters; allowed punctuation: ! & # $ ^ < > -) — set via TF_VAR_redis_password or a secrets backend"
  validation {
    condition     = can(regex("^[A-Za-z0-9!&#$^<>-]{16,128}$", var.redis_password))
    error_message = "redis_password must be 16-128 printable characters; allowed punctuation: ! & # $ ^ < > -"
  }
}

variable "alarm_email" {
  type        = string
  default     = ""
  description = "Optional email address for CloudWatch alarm notifications"
}

"#,
    );
    if !include_derived {
        return out;
    }
    let mut emitted = Vec::new();
    for spec in secret_specs(ir) {
        let Some(var_name) = spec.var_name else {
            continue;
        };
        if emitted.contains(&var_name) {
            continue;
        }
        emitted.push(var_name.clone());
        let description = format!(
            "Sensitive value for secret {} (set via TF_VAR_{} or a secrets backend)",
            spec.env_name, var_name
        );
        out.push_str(&format!(
            "variable \"{var_name}\" {{\n  type        = string\n  sensitive   = true\n  description = {}\n}}\n",
            quote(&description)
        ));
    }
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
    let mut hosts: Vec<u16> = Vec::new();
    for route in &routes {
        let port = &ir.compute[route.unit_idx].ports[route.port_idx];
        let host = port.host.unwrap_or(port.container);
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    let host_list = hosts
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let single = routes.len() == 1;
    let ingress_ports = if single {
        format!("var.certificate_arn != null ? [443, 80] : [{host_list}]")
    } else {
        format!("[{host_list}]")
    };
    let mut out = String::from(
        "# Public web routes serve HTTP unless certificate_arn is set; multiple routes keep HTTPS on each unique Compose host port (ALB cannot bind multiple listeners to 443). Review app auth/WAF before production.\n",
    );
    out.push_str(&format!(
        "resource \"aws_security_group\" \"alb\" {{\n  name   = {}\n  vpc_id = aws_vpc.main.id\n  dynamic \"ingress\" {{\n    for_each = {ingress_ports}\n    content {{\n      from_port   = ingress.value\n      to_port     = ingress.value\n      protocol    = \"tcp\"\n      cidr_blocks = [\"0.0.0.0/0\"]\n    }}\n  }}\n  egress {{\n    from_port   = 0\n    to_port     = 0\n    protocol    = \"-1\"\n    cidr_blocks = [var.vpc_cidr]\n  }}\n}}\n\n",
        scoped_name(ir, "alb-sg", 255)
    ));
    out.push_str(&format!(
        "resource \"aws_lb\" \"main\" {{\n  name               = {}\n  load_balancer_type = \"application\"\n  security_groups   = [aws_security_group.alb.id]\n  subnets            = [aws_subnet.public_a.id, aws_subnet.public_b.id]\n  depends_on         = [aws_route_table_association.public_a, aws_route_table_association.public_b]\n}}\n\n",
        scoped_name(ir, "alb", 32)
    ));
    let blocks = routes
        .iter()
        .map(|route| {
            format!(
                "{}\n\n{}",
                target_group_block(ir, route),
                listener_blocks(ir, route, single)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    out.push_str(&blocks);
    if single {
        out.push_str(
            "\n\nresource \"aws_lb_listener\" \"http_redirect\" {\n  count             = var.certificate_arn != null ? 1 : 0\n  load_balancer_arn = aws_lb.main.arn\n  port              = 80\n  protocol          = \"HTTP\"\n  default_action {\n    type = \"redirect\"\n    redirect {\n      port        = \"443\"\n      protocol    = \"HTTPS\"\n      status_code = \"HTTP_301\"\n    }\n  }\n}",
        );
    }
    out
}

fn target_group_block(ir: &ProjectIR, route: &Route) -> String {
    let unit = &ir.compute[route.unit_idx];
    let port = &unit.ports[route.port_idx];
    let path = crate::topology::healthcheck_path(unit).unwrap_or_else(|| "/".to_string());
    let (interval, timeout, unhealthy) = match &unit.healthcheck {
        Some(healthcheck) => (
            healthcheck.interval_seconds.clamp(5, 300),
            healthcheck.timeout_seconds.clamp(2, 120),
            healthcheck.retries.clamp(2, 10),
        ),
        None => (30, 5, 3),
    };
    format!(
        "resource \"aws_lb_target_group\" \"{}\" {{\n  name        = {}\n  port        = {}\n  protocol    = \"HTTP\"\n  vpc_id      = aws_vpc.main.id\n  target_type = \"ip\"\n  health_check {{\n    enabled             = true\n    healthy_threshold   = 2\n    unhealthy_threshold = {unhealthy}\n    interval            = {interval}\n    timeout             = {timeout}\n    path                = {}\n    port                = \"traffic-port\"\n    protocol            = \"HTTP\"\n    matcher             = \"200-399\"\n  }}\n}}",
        route.target_label,
        scoped_name(ir, &format!("tg-{}", route.target_label), 32),
        port.container,
        quote(&path)
    )
}

fn listener_blocks(ir: &ProjectIR, route: &Route, single: bool) -> String {
    let port = &ir.compute[route.unit_idx].ports[route.port_idx];
    let host = port.host.unwrap_or(port.container);
    let https_port = if single { 443 } else { host };
    format!(
        r#"resource "aws_lb_listener" "{}" {{
  count             = var.certificate_arn == null ? 1 : 0
  load_balancer_arn = aws_lb.main.arn
  port              = {host}
  protocol          = "HTTP"
  default_action {{
    type             = "forward"
    target_group_arn = aws_lb_target_group.{target}.arn
  }}
}}

resource "aws_lb_listener" "{}_https" {{
  count             = var.certificate_arn != null ? 1 : 0
  load_balancer_arn = aws_lb.main.arn
  port              = {https_port}
  protocol          = "HTTPS"
  ssl_policy        = "ELBSecurityPolicy-TLS13-1-2-2021-06"
  certificate_arn   = var.certificate_arn
  default_action {{
    type             = "forward"
    target_group_arn = aws_lb_target_group.{target}.arn
  }}
}}"#,
        route.label,
        route.label,
        target = route.target_label
    )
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
                "resource \"aws_security_group\" \"service_{label}\" {{\n  name = {}\n  vpc_id = aws_vpc.main.id\n  egress {{\n    from_port   = 0\n    to_port     = 0\n    protocol    = \"-1\"\n    cidr_blocks = [var.vpc_cidr]\n  }}\n  egress {{\n    from_port   = 443\n    to_port     = 443\n    protocol    = \"tcp\"\n    cidr_blocks = [\"0.0.0.0/0\"]\n  }}\n}}",
                scoped_name(ir, &format!("{label}-sg"), 255)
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
