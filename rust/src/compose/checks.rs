use super::*;
use crate::validation::{q, unresolved_interpolation, valid_env_name, valid_image_digest};

fn port_number(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && text.parse::<u16>().is_ok_and(|port| port > 0)
}

fn port_or_range(text: &str) -> bool {
    match text.split_once('-') {
        Some((start, end)) => {
            port_number(start)
                && port_number(end)
                && start.parse::<u16>().unwrap() <= end.parse::<u16>().unwrap()
        }
        None => port_number(text),
    }
}

fn valid_host_ip(ip: &str) -> bool {
    let ip = ip.trim();
    if ip.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let inner = ip
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(ip);
    inner.parse::<std::net::IpAddr>().is_ok()
}

fn valid_short_port(text: &str) -> bool {
    let text = text.trim();
    let (mapping, protocol) = match text.split_once('/') {
        Some((mapping, protocol)) => (mapping, Some(protocol)),
        None => (text, None),
    };
    if protocol.is_some_and(|p| !matches!(p, "tcp" | "udp" | "sctp")) {
        return false;
    }

    let rest = if let Some(bracketed) = mapping.strip_prefix('[') {
        let Some((ip, rest)) = bracketed.split_once(']') else {
            return false;
        };
        if ip.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        let Some(rest) = rest.strip_prefix(':') else {
            return false;
        };
        let parts: Vec<_> = rest.split(':').collect();
        return match parts.as_slice() {
            [container] => port_or_range(container),
            [host, container] => {
                (host.is_empty() || port_or_range(host)) && port_or_range(container)
            }
            _ => false,
        };
    } else {
        mapping
    };

    let parts: Vec<_> = rest.split(':').collect();
    match parts.as_slice() {
        [container] => port_or_range(container),
        [host, container] => (host.is_empty() || port_or_range(host)) && port_or_range(container),
        [ip, host, container] => {
            valid_host_ip(ip)
                && (host.is_empty() || port_or_range(host))
                && port_or_range(container)
        }
        _ => false,
    }
}

fn numeric_out_of_range(text: &str) -> bool {
    let text = text.trim();
    let rest = split_leading_host_ip(text)
        .map(|(_, rest)| rest)
        .unwrap_or(text);
    let parts: Vec<_> = rest.split(':').collect();
    if parts.len() > 2 {
        return false;
    }
    let mut any_out = false;
    for (index, part) in parts.iter().enumerate() {
        let number = if index == parts.len() - 1 {
            match part.split_once('/') {
                Some((number, "tcp" | "udp")) => number,
                Some(_) => return false,
                None => *part,
            }
        } else {
            *part
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        match number.parse::<u64>() {
            Ok(n) if (1..=65535).contains(&n) => {}
            Ok(_) => any_out = true,
            Err(_) => return false,
        }
    }
    any_out
}

pub(super) fn check(compose: &ComposeFile, diagnostics: &mut Vec<Diagnostic>) {
    for (name, service) in &compose.services {
        if !service.profiles.is_empty() {
            continue;
        }
        let service_name = q(name);
        let datastore = service
            .image
            .as_deref()
            .is_some_and(|image| datastore_engine(image).is_some());
        let mut error = |message: String| {
            diagnostics.push(Diagnostic::error(
                DiagnosticStage::Normalize,
                format!("service {service_name}: {message}"),
            ));
        };

        if let Some(image) = &service.image
            && !valid_image_digest(image)
        {
            error(
                "invalid image digest; expected sha256 with 64 hexadecimal characters, sha384 with 96, or sha512 with 128"
                    .to_string(),
            );
        }

        for key in service.environment.keys() {
            if !valid_env_name(key) {
                error(format!(
                    "invalid environment variable name {}; use letters, digits, underscores, dots, or hyphens",
                    q(key)
                ));
            }
        }

        for (field, ports) in [("ports", &service.ports), ("expose", &service.expose)] {
            for (index, port) in ports.iter().enumerate() {
                let valid = match port {
                    ComposePort::Short(text) => {
                        unresolved_interpolation(text) || valid_short_port(text)
                    }
                    ComposePort::Long {
                        published,
                        protocol,
                        host_ip,
                        ..
                    } => {
                        let published_valid = match published {
                            None => true,
                            Some(Published::Str(text)) => {
                                text.is_empty()
                                    || unresolved_interpolation(text)
                                    || port_or_range(text.trim())
                            }
                            Some(Published::Num(number)) => {
                                is_js_integer(*number) && (1.0..=65535.0).contains(number)
                            }
                        };
                        published_valid
                            && protocol.as_deref().is_none_or(|p| {
                                matches!(p, "tcp" | "udp" | "sctp") || unresolved_interpolation(p)
                            })
                            && host_ip.as_deref().is_none_or(|ip| {
                                ip.is_empty() || valid_host_ip(ip) || unresolved_interpolation(ip)
                            })
                    }
                };
                // Compute ports already receive detailed range errors during normalization.
                let existing_range_error = !datastore
                    && match port {
                        ComposePort::Short(text) => numeric_out_of_range(text),
                        ComposePort::Long { .. } => false,
                    };
                if !valid && !existing_range_error {
                    error(format!(
                        "{field}.{index}: invalid port mapping; use ports between 1 and 65535, a valid host IP, and protocol tcp or udp"
                    ));
                }
            }
        }

        if datastore && let Some(deploy) = &service.deploy {
            if let Some(memory) = &deploy.memory
                && !unresolved_interpolation(memory)
                && !memory_to_mb(memory).is_some_and(|m| m.is_finite() && m > 0.0)
            {
                error("invalid memory limit; use a positive size such as 512M or 2G".to_string());
            }
            if let Some(cpu) = &deploy.cpus {
                let unresolved =
                    matches!(cpu, CpuValue::Str(text) if unresolved_interpolation(text));
                let value = match cpu {
                    CpuValue::Str(text) => js_to_number(text),
                    CpuValue::Num(number) => *number,
                };
                if !unresolved && (!value.is_finite() || value <= 0.0) {
                    error("invalid CPU limit; use a finite number greater than 0".to_string());
                }
            }
        }

        if let Some(health) = &service.healthcheck {
            for (field, value) in [("interval", &health.interval), ("timeout", &health.timeout)] {
                if datastore
                    && let Some(value) = value
                    && !unresolved_interpolation(value)
                    && !duration_to_seconds(value)
                        .is_some_and(|seconds| seconds.is_finite() && seconds <= MAX_U32)
                {
                    error(format!(
                        "invalid healthcheck {field}; use a nonnegative duration such as 30s or 1m30s"
                    ));
                }
            }
            let invalid_test = match &health.test {
                Some(Argv::String(text)) => text.trim().is_empty(),
                Some(Argv::Array(items)) => {
                    items.first().is_none_or(|first| first.trim().is_empty())
                        || (matches!(items.first().map(String::as_str), Some("CMD" | "CMD-SHELL"))
                            && items.get(1).is_none_or(|arg| arg.trim().is_empty()))
                        || (items.first().is_some_and(|first| first == "NONE") && items.len() != 1)
                }
                None => false,
            };
            if invalid_test && health.disable != Some(true) {
                error("invalid healthcheck test; provide a nonempty check command".to_string());
            }
        }

        if let Some(image) = &service.image
            && let Some((base, _)) = image.split_once('@')
            && datastore_engine(image).is_some()
            && !base.rsplit('/').next().unwrap_or(base).contains(':')
        {
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Normalize,
                format!(
                    "datastore {}: image digest does not specify a database version; using the default version for this engine; add a version tag before the digest to select a version",
                    q(name)
                ),
            ));
        }
    }
}

/// Remove values that could not be resolved during interpolation. The
/// interpolation diagnostic remains a manual requirement.
pub(super) fn remove_unresolved(compose: &mut ComposeFile) {
    for (_, service) in &mut compose.services {
        let unresolved_port = |port: &ComposePort| match port {
            ComposePort::Short(text) => unresolved_interpolation(text),
            ComposePort::Long {
                published,
                protocol,
                host_ip,
                ..
            } => {
                matches!(published, Some(Published::Str(text)) if unresolved_interpolation(text))
                    || protocol.as_deref().is_some_and(unresolved_interpolation)
                    || host_ip.as_deref().is_some_and(unresolved_interpolation)
            }
        };
        service.ports.retain(|port| !unresolved_port(port));
        service.expose.retain(|port| !unresolved_port(port));
        if let Some(deploy) = &mut service.deploy {
            if deploy
                .memory
                .as_deref()
                .is_some_and(unresolved_interpolation)
            {
                deploy.memory = None;
            }
            if matches!(&deploy.cpus, Some(CpuValue::Str(text)) if unresolved_interpolation(text)) {
                deploy.cpus = None;
            }
        }
        if let Some(health) = &mut service.healthcheck {
            if health
                .interval
                .as_deref()
                .is_some_and(unresolved_interpolation)
            {
                health.interval = None;
            }
            if health
                .timeout
                .as_deref()
                .is_some_and(unresolved_interpolation)
            {
                health.timeout = None;
            }
        }
    }
}

const SERVICE_FIELDS: &[&str] = &[
    "image",
    "build",
    "ports",
    "expose",
    "labels",
    "environment",
    "env_file",
    "volumes",
    "depends_on",
    "networks",
    "healthcheck",
    "entrypoint",
    "command",
    "profiles",
    "deploy",
    "secrets",
    "external_links",
];

const KNOWN_UNSUPPORTED: &[&str] = &[
    "annotations",
    "attach",
    "blkio_config",
    "cap_add",
    "cap_drop",
    "cgroup",
    "cgroup_parent",
    "configs",
    "container_name",
    "cpu_count",
    "cpu_percent",
    "cpu_period",
    "cpu_quota",
    "cpu_rt_period",
    "cpu_rt_runtime",
    "cpu_shares",
    "cpus",
    "cpuset",
    "credential_spec",
    "develop",
    "device_cgroup_rules",
    "devices",
    "dns",
    "dns_opt",
    "dns_search",
    "domainname",
    "extends",
    "extra_hosts",
    "gpus",
    "group_add",
    "hostname",
    "init",
    "ipc",
    "isolation",
    "label_file",
    "links",
    "logging",
    "mac_address",
    "mem_limit",
    "mem_reservation",
    "mem_swappiness",
    "memswap_limit",
    "models",
    "network_mode",
    "oom_kill_disable",
    "oom_score_adj",
    "pid",
    "pids_limit",
    "platform",
    "post_start",
    "pre_start",
    "pre_stop",
    "privileged",
    "provider",
    "pull_policy",
    "read_only",
    "restart",
    "runtime",
    "scale",
    "security_opt",
    "shm_size",
    "stdin_open",
    "stop_grace_period",
    "stop_signal",
    "storage_opt",
    "sysctls",
    "tmpfs",
    "tty",
    "ulimits",
    "use_api_socket",
    "user",
    "userns_mode",
    "uts",
    "volumes_from",
    "working_dir",
];

fn unsupported(
    value: Option<&Value>,
    location: &str,
    prefix: &str,
    supported: &[&str],
    service_level: bool,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(map) = value.and_then(Value::as_mapping) else {
        return;
    };
    for key in map.keys() {
        let Some(key) = key_to_string(key) else {
            continue;
        };
        if key.starts_with("x-") || supported.contains(&key.as_str()) {
            continue;
        }
        let known = service_level && KNOWN_UNSUPPORTED.contains(&key.as_str());
        let hint = if known {
            String::new()
        } else {
            crate::spec::suggestion(&key, supported.iter().copied())
                .map(|candidate| format!("; did you mean {}?", q(&format!("{prefix}{candidate}"))))
                .unwrap_or_default()
        };
        diagnostics.push(Diagnostic::warning(
            DiagnosticStage::Normalize,
            format!(
                "{location}: unsupported Compose field {} is ignored{hint}",
                q(&format!("{prefix}{key}"))
            ),
        ));
    }
}

pub(super) fn unsupported_fields(root: &Value) -> Vec<Diagnostic> {
    let diagnostics = collect_unsupported_fields(root);
    let mut grouped: IndexMap<String, Vec<String>> = IndexMap::new();
    for diagnostic in diagnostics {
        if let Some((location, rest)) = diagnostic
            .message
            .split_once(": unsupported Compose field ")
        {
            grouped
                .entry(location.to_string())
                .or_default()
                .push(rest.replacen(" is ignored", "", 1));
        }
    }
    grouped
        .into_iter()
        .map(|(location, fields)| {
            let message = if fields.len() == 1 {
                format!(
                    "{location}: unsupported Compose field {} is ignored",
                    fields[0]
                )
            } else {
                format!(
                    "{location}: unsupported Compose fields are ignored: {}",
                    fields.join(", ")
                )
            };
            Diagnostic::warning(DiagnosticStage::Normalize, message)
        })
        .collect()
}

fn collect_unsupported_fields(root: &Value) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    unsupported(
        Some(root),
        "Compose file",
        "",
        &[
            "name", "version", "services", "volumes", "networks", "secrets",
        ],
        false,
        &mut diagnostics,
    );
    let Some(services) = root.get("services").and_then(Value::as_mapping) else {
        return diagnostics;
    };
    for (name, service) in services {
        if service
            .get("profiles")
            .and_then(Value::as_sequence)
            .is_some_and(|profiles| !profiles.is_empty())
        {
            continue;
        }
        let location = format!("service {}", q(&key_to_string(name).unwrap_or_default()));
        unsupported(
            Some(service),
            &location,
            "",
            SERVICE_FIELDS,
            true,
            &mut diagnostics,
        );

        let deploy = service.get("deploy");
        let resources = deploy.and_then(|d| d.get("resources"));
        for (value, prefix, supported) in [
            (deploy, "deploy.", &["resources"][..]),
            (resources, "deploy.resources.", &["limits"][..]),
            (
                resources.and_then(|r| r.get("limits")),
                "deploy.resources.limits.",
                &["cpus", "memory"][..],
            ),
            (
                service.get("healthcheck"),
                "healthcheck.",
                &["test", "interval", "timeout", "retries", "disable"][..],
            ),
            (service.get("build"), "build.", &["context"][..]),
        ] {
            unsupported(value, &location, prefix, supported, false, &mut diagnostics);
        }

        if let Some(networks) = service.get("networks").and_then(Value::as_mapping) {
            for (network, config) in networks {
                let prefix = format!("networks.{}.", key_to_string(network).unwrap_or_default());
                unsupported(
                    Some(config),
                    &location,
                    &prefix,
                    &["aliases"],
                    false,
                    &mut diagnostics,
                );
            }
        }
        for field in ["ports", "expose"] {
            if let Some(ports) = service.get(field).and_then(Value::as_sequence) {
                for (index, port) in ports.iter().enumerate() {
                    unsupported(
                        Some(port),
                        &location,
                        &format!("{field}.{index}."),
                        &["target", "published", "protocol", "host_ip"],
                        false,
                        &mut diagnostics,
                    );
                }
            }
        }
    }
    diagnostics
}

/// Validate resource and health-check settings that are not transferred to ProjectIR.
pub(super) fn additional_values(root: &Value) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let Some(services) = root.get("services").and_then(Value::as_mapping) else {
        return diagnostics;
    };
    for (name, service) in services {
        if service
            .get("profiles")
            .and_then(Value::as_sequence)
            .is_some_and(|profiles| !profiles.is_empty())
        {
            continue;
        }
        let location = format!("service {}", q(&key_to_string(name).unwrap_or_default()));
        let scalar = |value: &Value| match value {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(number_to_js_string(n)),
            _ => None,
        };
        let mut report = |field: &str| {
            diagnostics.push(Diagnostic::error(
                DiagnosticStage::Normalize,
                format!("{location}: invalid {field}"),
            ));
        };
        if let Some(health) = service.get("healthcheck") {
            for field in ["start_period", "start_interval"] {
                if let Some(value) = health.get(field) {
                    let valid = scalar(value).is_some_and(|text| {
                        unresolved_interpolation(&text)
                            || duration_to_seconds(&text)
                                .is_some_and(|n| n.is_finite() && n <= MAX_U32)
                    });
                    if !valid {
                        report(&format!("healthcheck {field}"));
                    }
                }
            }
        }
        let reservations = service
            .get("deploy")
            .and_then(|d| d.get("resources"))
            .and_then(|r| r.get("reservations"));
        if let Some(reservations) = reservations {
            if !reservations.is_mapping() {
                report("deploy.resources.reservations");
            } else {
                if let Some(cpu) = reservations.get("cpus")
                    && !scalar(cpu).is_some_and(|text| {
                        let n = js_to_number(&text);
                        unresolved_interpolation(&text) || (n.is_finite() && n > 0.0)
                    })
                {
                    report("deploy.resources.reservations.cpus");
                }
                if let Some(memory) = reservations.get("memory")
                    && !scalar(memory).is_some_and(|text| {
                        unresolved_interpolation(&text)
                            || memory_to_mb(&text).is_some_and(|n| n.is_finite() && n > 0.0)
                            || text.parse::<u64>().is_ok_and(|n| n > 0)
                    })
                {
                    report("deploy.resources.reservations.memory");
                }
            }
        }
        for field in ["cpus", "mem_limit", "mem_reservation"] {
            if let Some(value) = service.get(field) {
                let valid = scalar(value).is_some_and(|text| {
                    if unresolved_interpolation(&text) {
                        return true;
                    }
                    if field == "cpus" {
                        let n = js_to_number(&text);
                        n.is_finite() && n > 0.0
                    } else {
                        memory_to_mb(&text).is_some_and(|n| n.is_finite() && n > 0.0)
                            || text.parse::<u64>().is_ok_and(|n| n > 0)
                    }
                });
                if !valid {
                    report(field);
                }
            }
        }
    }
    diagnostics
}
