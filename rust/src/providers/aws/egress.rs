use super::*;
use crate::providers::connections as common;

pub(super) const EGRESS_VARIABLE: &str = "dodeploy_external_egress_cidrs";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExternalEndpoint {
    pub unit: String,
    pub host: String,
    pub port: u16,
}

impl ExternalEndpoint {
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.unit, self.host, self.port)
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    let lower = scheme.to_ascii_lowercase();
    let base = if lower == "mongodb+srv" {
        "mongodb"
    } else {
        lower.split('+').next().unwrap_or("")
    };
    match base {
        "postgres" | "postgresql" => Some(5432),
        "mysql" | "mariadb" | "maria" => Some(3306),
        "redis" | "rediss" => Some(6379),
        "mongo" | "mongodb" => Some(27017),
        "amqp" => Some(5672),
        "amqps" => Some(5671),
        "mqtt" => Some(1883),
        "mqtts" => Some(8883),
        "kafka" => Some(9092),
        "nats" => Some(4222),
        "tls" => None,
        _ => None,
    }
}

fn broker_port(prefix: &str) -> Option<u16> {
    let upper = prefix.to_ascii_uppercase();
    for token in upper.split(['_', '-']) {
        match token {
            "KAFKA" => return Some(9092),
            "RABBITMQ" | "RABBIT" | "AMQP" => return Some(5672),
            "MQTT" => return Some(1883),
            "NATS" => return Some(4222),
            "BROKER" | "BROKERS" => return Some(5672),
            _ => {}
        }
    }
    None
}

fn variable_port(key: &str) -> Option<(String, u16)> {
    let upper = key.to_ascii_uppercase();
    let prefix = common::host_prefix(key)
        .or_else(|| common::address_prefix(key))
        .map(str::to_string)
        .or_else(|| {
            for suffix in [
                "_BROKERS",
                "_BROKER",
                "_BOOTSTRAP_SERVERS",
                "_SERVERS",
                "_NODES",
                "_ADDRESSES",
            ] {
                if upper.ends_with(suffix) && broker_port(&upper).is_some() {
                    return Some(key[..key.len() - suffix.len()].to_string());
                }
            }
            None
        })?;
    let port = match common::prefix_family(&prefix) {
        Some(common::Family::Relational) => {
            let p = prefix.to_ascii_uppercase();
            if p.contains("MYSQL") || p.contains("MARIADB") {
                3306
            } else {
                5432
            }
        }
        Some(common::Family::Redis) => 6379,
        Some(common::Family::Mongo) => 27017,
        None => broker_port(&prefix).or_else(|| broker_port(key))?,
    };
    Some((prefix, port))
}

fn valid_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn local_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "0.0.0.0"
        || lower == "[::1]"
        || lower == "[::]"
        || lower == "::1"
        || lower
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn split_address(value: &str) -> Option<(&str, Option<u16>)> {
    let value = value.trim();
    if value.starts_with('[') {
        let close = value.find(']')?;
        let host = &value[..=close];
        let rest = &value[close + 1..];
        if rest.is_empty() {
            return Some((host, None));
        }
        let port = rest.strip_prefix(':')?.parse::<u16>().ok()?;
        return (port > 0).then_some((host, Some(port)));
    }
    match value.rsplit_once(':') {
        Some((host, port)) => {
            let port = port.parse::<u16>().ok().filter(|p| *p > 0)?;
            Some((host, Some(port)))
        }
        None => Some((value, None)),
    }
}

pub(super) fn external_endpoints(ir: &ProjectIR) -> Vec<ExternalEndpoint> {
    let mut result: Vec<ExternalEndpoint> = Vec::new();
    for unit in &ir.compute {
        if unit.kind == ComputeKind::Stateful {
            continue;
        }
        let mut add = |host: &str, port: u16| {
            if !valid_host(host)
                || local_host(host)
                || ir.compute.iter().any(|c| c.name == host)
                || ir.datastores.iter().any(|d| d.name == host)
            {
                return;
            }
            let endpoint = ExternalEndpoint {
                unit: unit.name.clone(),
                host: host.to_string(),
                port,
            };
            if !result.contains(&endpoint) {
                result.push(endpoint);
            }
        };
        for (key, value) in &unit.env {
            if is_file_secret(unit, key) {
                continue;
            }
            for url in crate::topology::parse_urls(value) {
                if let Some(default) = default_port(url.scheme) {
                    add(url.host, url.port.unwrap_or(default));
                }
            }
            // MongoDB seed lists separate authorities with commas.
            for (start, _) in value.match_indices("mongodb://") {
                let rest = &value[start + "mongodb://".len()..];
                let authority = rest
                    .split(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace())
                    .next()
                    .unwrap_or("");
                let hosts = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
                if hosts.contains(',') {
                    for host in hosts.split(',') {
                        if let Some((host, port)) = split_address(host) {
                            add(host, port.unwrap_or(27017));
                        }
                    }
                }
            }

            if value.contains("://") {
                continue;
            }
            if let Some((prefix, default)) = variable_port(key) {
                // Do not copy values declared secret into network configuration.
                if unit.secrets.contains(key) {
                    continue;
                }
                let paired = unit.env.iter().find_map(|(other, port)| {
                    common::port_prefix(other)
                        .filter(|p| p.eq_ignore_ascii_case(&prefix))
                        .filter(|_| !unit.secrets.contains(other))
                        .and_then(|_| port.trim().parse::<u16>().ok())
                        .filter(|p| *p > 0)
                });
                for part in value.split([',', ';']) {
                    if let Some((host, port)) = split_address(part) {
                        add(host, port.or(paired).unwrap_or(default));
                    }
                }
            }
        }
    }
    result
}

fn group_for(ir: &ProjectIR, endpoint: &ExternalEndpoint) -> String {
    let ec2 = ir
        .compute
        .iter()
        .any(|u| u.name == endpoint.unit && u.target == Some(ComputeTarget::Ec2));
    if ec2 {
        "ec2_box".to_string()
    } else {
        format!("service_{}", tf_name(&endpoint.unit))
    }
}

pub(super) fn egress_blocks(ir: &ProjectIR, group: &str) -> String {
    let mut out = String::new();
    for endpoint in external_endpoints(ir) {
        if group_for(ir, &endpoint) != group {
            continue;
        }
        let key = quote(&endpoint.key());
        out.push_str(&format!(
            "\n  dynamic \"egress\" {{\n    for_each = lookup(var.{EGRESS_VARIABLE}, {key}, [])\n    content {{\n      from_port        = {}\n      to_port          = {}\n      protocol         = \"tcp\"\n      cidr_blocks      = strcontains(egress.value, \":\") ? [] : [egress.value]\n      ipv6_cidr_blocks = strcontains(egress.value, \":\") ? [egress.value] : []\n    }}\n  }}",
            endpoint.port, endpoint.port
        ));
    }
    out
}

pub(super) fn egress_variable(ir: &ProjectIR) -> String {
    let endpoints = external_endpoints(ir);
    if endpoints.is_empty() {
        return String::new();
    }
    let keys = endpoints
        .iter()
        .map(|endpoint| quote(&endpoint.key()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"variable "{EGRESS_VARIABLE}" {{
  type        = map(list(string))
  default     = {{}}
  nullable    = false
  description = "Destination CIDRs for external databases, caches, and brokers, keyed by service|host|port"
  validation {{
    condition = alltrue([
      for key, cidrs in var.{EGRESS_VARIABLE} :
      contains([{keys}], key) && alltrue([for cidr in cidrs : can(cidrhost(cidr, 0))])
    ])
    error_message = "Use only the generated service|host|port keys and valid IPv4 or IPv6 CIDR blocks."
  }}
}}

"#
    )
}

pub(super) fn egress_diagnostics(ir: &ProjectIR) -> Vec<String> {
    external_endpoints(ir)
        .into_iter()
        .filter(|endpoint| endpoint.port != 443)
        .map(|endpoint| {
            format!(
                "{}: external connection to {} on TCP port {} requires destination CIDRs; set var.{EGRESS_VARIABLE}[{}] to the permitted network ranges",
                quote(&endpoint.unit),
                quote(&endpoint.host),
                endpoint.port,
                quote(&endpoint.key())
            )
        })
        .collect()
}
