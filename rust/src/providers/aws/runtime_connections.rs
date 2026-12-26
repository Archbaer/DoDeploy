use super::*;
use crate::providers::connections as common;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ComputeAddress {
    CloudMap,
    Docker(String),
    AppRunner(String),
    Manual(String),
}

fn runtime(unit: &ComputeUnit) -> ComputeTarget {
    unit.target.unwrap_or(ComputeTarget::Fargate)
}

pub(super) fn discovery_enabled(ir: &ProjectIR) -> bool {
    ir.network.service_discovery
        || ir.compute.iter().any(|unit| {
            unit.env.iter().any(|(key, value)| {
                if unit.secrets.contains(key) || common::is_non_network_key(key) {
                    return false;
                }
                crate::providers::references::extract(key, value)
                    .iter()
                    .filter(|reference| {
                        reference.kind != crate::providers::references::ReferenceKind::Url
                    })
                    .any(|reference| {
                        reference.host != unit.name
                            && ir.compute.iter().any(|target| {
                                target.name == reference.host
                                    && is_fargate_target(target)
                                    && target.kind != ComputeKind::Stateful
                            })
                    })
            })
        })
}

pub(super) fn apprunner_port(unit: &ComputeUnit) -> u16 {
    unit.ports
        .iter()
        .find(|port| port.public && port.protocol == Protocol::Tcp)
        .or_else(|| unit.ports.first())
        .map(|port| port.container)
        .unwrap_or(8080)
}

fn references(unit: &ComputeUnit, target: &str) -> bool {
    unit.env.iter().any(|(key, value)| {
        common::network_reference(key, value).is_some_and(|(host, _)| host == target)
            || crate::topology::parse_urls(value)
                .iter()
                .any(|url| url.host == target)
            || value
                .split([',', ';'])
                .any(|part| common::bare_host_port(part).is_some_and(|(host, _)| host == target))
    })
}

/// App Runner edges that can be rendered directly without creating a Terraform cycle.
fn automatic_apprunner_edge(ir: &ProjectIR, source: &str, target: &str) -> bool {
    let runners: Vec<&ComputeUnit> = ir
        .compute
        .iter()
        .filter(|u| u.target == Some(ComputeTarget::Apprunner))
        .collect();
    let mut accepted: Vec<(&str, &str)> = Vec::new();
    for from in &runners {
        for to in &runners {
            if from.name == to.name || !references(from, &to.name) {
                continue;
            }
            // Accept the edge only if the destination cannot already reach the source.
            let mut stack = vec![to.name.as_str()];
            let mut seen: Vec<&str> = Vec::new();
            let mut cycle = false;
            while let Some(current) = stack.pop() {
                if current == from.name {
                    cycle = true;
                    break;
                }
                if seen.contains(&current) {
                    continue;
                }
                seen.push(current);
                for (a, b) in &accepted {
                    if *a == current {
                        stack.push(*b);
                    }
                }
            }
            if !cycle {
                accepted.push((from.name.as_str(), to.name.as_str()));
            }
        }
    }
    accepted.contains(&(source, target))
}

pub(super) fn apprunner_host_variable(target: &ComputeUnit) -> String {
    let mut name = format!("dodeploy_apprunner_{}_host", tf_name(&target.name));
    name = name.replace('-', "_");
    name
}

pub(super) fn compute_address(
    ir: &ProjectIR,
    source: &ComputeUnit,
    target: &ComputeUnit,
) -> ComputeAddress {
    if target.kind == ComputeKind::Stateful {
        return ComputeAddress::Manual(
            "the destination is a stateful service that is not deployed automatically".to_string(),
        );
    }
    match (runtime(source), runtime(target)) {
        (ComputeTarget::Ec2, ComputeTarget::Ec2) => {
            ComputeAddress::Docker(ec2_address(target))
        }
        (_, ComputeTarget::Ec2) => ComputeAddress::Manual(
            "the destination runs on EC2 and is not registered with Cloud Map; expose it through a load balancer or move it to Fargate"
                .to_string(),
        ),
        (ComputeTarget::Apprunner, ComputeTarget::Apprunner)
            if !automatic_apprunner_edge(ir, &source.name, &target.name) =>
        {
            ComputeAddress::AppRunner(format!("var.{}", apprunner_host_variable(target)))
        }
        (_, ComputeTarget::Apprunner) => ComputeAddress::AppRunner(format!(
            "aws_apprunner_service.{}.service_url",
            tf_name(&target.name)
        )),
        (_, ComputeTarget::Fargate) => {
            if discovery_enabled(ir) {
                ComputeAddress::CloudMap
            } else {
                ComputeAddress::Manual(
                    "service discovery is disabled; enable network.serviceDiscovery".to_string(),
                )
            }
        }
    }
}

/// DNS name of an EC2 container on the shared Docker network.
pub(super) fn ec2_address(unit: &ComputeUnit) -> String {
    discovery_service_name(&unit.name)
}

pub(super) fn uses_ec2_network(ir: &ProjectIR) -> bool {
    ec2_unit_indices(ir).len() > 1
}

fn uses_apprunner_variable(ir: &ProjectIR, source: &ComputeUnit, target: &ComputeUnit) -> bool {
    let interpolation = format!("${{var.{}}}", apprunner_host_variable(target));
    source.env.iter().any(|(key, value)| {
        let rendered = !is_aws_secret(ir, source, key, value)
            || common::internal_service_url(ir, source, key).is_some();
        rendered
            && translate_env(ir, source, key, value)
                .hcl()
                .contains(&interpolation)
    })
}

pub(super) fn cyclic_apprunner_targets(ir: &ProjectIR) -> Vec<&ComputeUnit> {
    let mut result: Vec<&ComputeUnit> = Vec::new();
    for source in &ir.compute {
        if source.target != Some(ComputeTarget::Apprunner) {
            continue;
        }
        for target in &ir.compute {
            if target.target == Some(ComputeTarget::Apprunner)
                && source.name != target.name
                && target.kind != ComputeKind::Stateful
                && references(source, &target.name)
                && uses_apprunner_variable(ir, source, target)
                && !automatic_apprunner_edge(ir, &source.name, &target.name)
                && !result.iter().any(|u| u.name == target.name)
            {
                result.push(target);
            }
        }
    }
    result
}

pub(super) fn apprunner_needs_vpc(ir: &ProjectIR, unit: &ComputeUnit) -> bool {
    if unit.target != Some(ComputeTarget::Apprunner) {
        return false;
    }
    referenced_connections(ir, unit).iter().any(|(name, _)| {
        ir.datastores.iter().any(|d| &d.name == name)
            || ir.compute.iter().any(|c| {
                &c.name == name
                    && c.target != Some(ComputeTarget::Apprunner)
                    && c.kind != ComputeKind::Stateful
            })
    }) || external_endpoints(ir)
        .iter()
        .any(|endpoint| endpoint.unit == unit.name)
}

pub(super) fn apprunner_host_variables(ir: &ProjectIR) -> String {
    let mut out = String::new();
    for target in cyclic_apprunner_targets(ir) {
        let name = apprunner_host_variable(target);
        let description = format!(
            "Hostname of App Runner service {} without a scheme or port; used to break a cyclic service reference",
            target.name
        );
        out.push_str(&format!(
            "variable \"{name}\" {{\n  type        = string\n  nullable    = false\n  description = {}\n  validation {{\n    condition     = can(regex(\"^[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?$\", var.{name}))\n    error_message = \"Provide a DNS hostname without a scheme, port, or path.\"\n  }}\n}}\n\n",
            quote(&description)
        ));
    }
    out
}
