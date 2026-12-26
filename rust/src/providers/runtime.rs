use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::ir::{ComputeUnit, Diagnostic, DiagnosticStage, Protocol};

/// Return the explicit registry of a container image, if it has one.
pub(crate) fn image_registry(image: &str) -> Option<&str> {
    image.split_once('/').map(|(host, _)| host).filter(|host| {
        host.contains('.') || host.contains(':') || host.eq_ignore_ascii_case("localhost")
    })
}

/// Whether an image comes from a registry that cloud runtimes cannot reach.
pub(crate) fn is_local_registry(image: &str) -> bool {
    let Some(registry) = image_registry(image) else {
        return false;
    };
    let host = if let Some(bracketed) = registry.strip_prefix('[') {
        let Some((host, rest)) = bracketed.split_once(']') else {
            return false;
        };
        if !rest.is_empty()
            && !rest
                .strip_prefix(':')
                .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
        {
            return false;
        }
        host
    } else {
        registry.split(':').next().unwrap_or(registry)
    };
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip == Ipv4Addr::UNSPECIFIED,
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip == Ipv6Addr::UNSPECIFIED
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| mapped.is_loopback() || mapped == Ipv4Addr::UNSPECIFIED)
        }
        Err(_) => false,
    }
}

/// The listening port declared by a non-secret PORT environment variable.
pub(crate) fn declared_port(unit: &ComputeUnit) -> Option<u16> {
    if unit.secrets.iter().any(|key| key == "PORT") {
        return None;
    }
    unit.env
        .get("PORT")
        .and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|port| *port > 0)
}

/// Select the container port for a runtime with a single ingress port.
/// Public TCP ports retain precedence; otherwise PORT identifies the listener.
pub(crate) fn internal_or_public_port(unit: &ComputeUnit) -> Option<u16> {
    unit.ports
        .iter()
        .find(|port| port.public && port.protocol == Protocol::Tcp)
        .map(|port| port.container)
        .or_else(|| declared_port(unit))
        .or_else(|| {
            unit.ports
                .iter()
                .find(|port| port.protocol == Protocol::Tcp)
                .map(|port| port.container)
        })
}

/// Report an ambiguous or conflicting internal port selection without exposing values.
pub(crate) fn internal_port_diagnostic(unit: &ComputeUnit) -> Option<Diagnostic> {
    if unit
        .ports
        .iter()
        .any(|port| port.public && port.protocol == Protocol::Tcp)
    {
        return None;
    }
    let tcp: indexmap::IndexSet<u16> = unit
        .ports
        .iter()
        .filter(|port| port.protocol == Protocol::Tcp)
        .map(|port| port.container)
        .collect();
    let selected = internal_or_public_port(unit)?;
    let name = crate::hcl::quote(&unit.name);
    let message = match declared_port(unit) {
        Some(port) if !tcp.is_empty() && !tcp.contains(&port) => format!(
            "service {name}: PORT {port} does not match any declared TCP port; internal ingress uses {port}; verify the application's listening port"
        ),
        Some(_) => return None,
        None if unit.env.contains_key("PORT") || unit.secrets.iter().any(|key| key == "PORT") => {
            format!(
                "service {name}: PORT is not a valid non-secret port number; internal ingress uses {selected}; set PORT to the application's listening port"
            )
        }
        None => return None,
    };
    Some(Diagnostic::warning(DiagnosticStage::Render, message))
}

pub(crate) fn valid_secret_file_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/run/secrets/") else {
        return false;
    };
    !rest.is_empty()
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Original file path for a secret mounted into an EC2 container.
pub(crate) fn ec2_secret_file<'a>(unit: &'a ComputeUnit, key: &str) -> Option<&'a str> {
    use crate::providers::connections::{is_file_secret, unit_secret_keys};
    if unit.target != Some(crate::ir::ComputeTarget::Ec2) || !is_file_secret(unit, key) {
        return None;
    }
    let path = unit.env.get(key)?.trim();
    if !valid_secret_file_path(path) {
        return None;
    }
    let conflict = unit_secret_keys(unit).into_iter().any(|other| {
        if other == key || !is_file_secret(unit, other) {
            return false;
        }
        let other_path = unit.env[other].trim();
        other_path == path
            || other_path.starts_with(&format!("{path}/"))
            || path.starts_with(&format!("{other_path}/"))
    });
    (!conflict).then_some(path)
}
