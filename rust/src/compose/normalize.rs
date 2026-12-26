use super::*;

pub(super) struct RawCompute {
    pub(super) name: String,
    pub(super) kind: ComputeKind,
    pub(super) execution: Option<crate::ir::ExecutionMode>,
    pub(super) image: Option<String>,
    pub(super) build_context: Option<String>,
    pub(super) ports: Vec<RawPort>,
    pub(super) cpu: Option<f64>,
    pub(super) memory_mb: Option<f64>,
    pub(super) env: IndexMap<String, String>,
    pub(super) secrets: Vec<String>,
    pub(super) command: Option<Vec<String>>,
    pub(super) entrypoint: Option<Vec<String>>,
    pub(super) healthcheck: Option<RawHealthcheck>,
    pub(super) depends_on: Vec<String>,
    pub(super) secret_mounts: Vec<crate::ir::SecretMount>,
}

pub(super) struct RawPort {
    pub(super) container: f64,
    pub(super) host: Option<f64>,
    pub(super) protocol: Protocol,
    pub(super) public: bool,
}

pub(super) struct RawHealthcheck {
    pub(super) command: Vec<String>,
    pub(super) interval_seconds: f64,
    pub(super) timeout_seconds: f64,
    pub(super) retries: f64,
}

pub(super) struct RawDatastore {
    pub(super) name: String,
    pub(super) engine: DatastoreEngine,
    pub(super) version: Option<String>,
    pub(super) username: Option<String>,
    pub(super) database: Option<String>,
}

pub(super) fn normalize_compose(compose: ComposeFile) -> (Option<ProjectIR>, Vec<Diagnostic>) {
    let ComposeFile {
        name,
        services,
        volumes,
        ..
    } = compose;
    let mut diagnostics = Vec::new();
    let mut compute = Vec::new();
    let mut datastores = Vec::new();
    let mut shared_by: IndexMap<String, Vec<String>> = IndexMap::new();

    let compute_names: Vec<String> = services
        .iter()
        .filter(|(_, service)| {
            !service
                .image
                .as_deref()
                .is_some_and(|image| datastore_engine(image).is_some())
        })
        .map(|(name, _)| name.clone())
        .collect();
    let inbound: IndexSet<String> = services
        .iter()
        .filter(|(name, _)| compute_names.contains(name))
        .flat_map(|(name, service)| {
            crate::topology::service_refs(&service.environment, &compute_names)
                .into_iter()
                .filter(move |reference| reference.service != *name)
                .map(|reference| reference.service)
        })
        .collect();

    for (service_name, service) in services {
        if !service.profiles.is_empty() {
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Normalize,
                format!(
                    "service \"{service_name}\" has profiles [{}] and is ignored; only default-profile services are deployed",
                    service.profiles.join(", ")
                ),
            ));
            continue;
        }

        let image = service.image.clone();
        if let Some(image_value) = &image
            && let Some((engine, version)) = datastore_engine(image_value)
        {
            diagnostics.extend(datastore_diagnostics(
                &service_name,
                &service,
                volumes.as_ref(),
            ));
            let (username, database) = datastore_contract(engine, &service.environment);
            datastores.push(RawDatastore {
                name: service_name,
                engine,
                version,
                username,
                database,
            });
            continue;
        }

        let env = service.environment;
        let labels = service.labels;
        let secrets = env
            .iter()
            .filter(|(key, value)| crate::secret_detection::is_secret_env(key, value))
            .map(|(key, _)| key.clone())
            .collect();
        let mut ports = Vec::new();
        for spec in &service.ports {
            if let Some(port) = to_port(spec, &service_name, &mut diagnostics) {
                ports.push(port);
            }
        }
        for spec in &service.expose {
            if let Some(mut port) = to_port(spec, &service_name, &mut diagnostics) {
                port.host = None;
                port.public = false;
                if !ports
                    .iter()
                    .any(|existing| existing.container == port.container)
                {
                    ports.push(port);
                }
            }
        }

        let mut memory_mb = None;
        if let Some(limits) = &service.deploy
            && let Some(raw_memory) = &limits.memory
        {
            let parsed = memory_to_mb(raw_memory);
            if parsed.is_none() {
                diagnostics.push(Diagnostic::error(
                    DiagnosticStage::Normalize,
                    format!("service \"{service_name}\": cannot parse memory limit; value omitted"),
                ));
            }
            memory_mb = parsed;
        }
        let cpu = service
            .deploy
            .as_ref()
            .and_then(|limits| limits.cpus.as_ref())
            .map(|value| match value {
                CpuValue::Str(text) => js_to_number(text),
                CpuValue::Num(number) => *number,
            });

        let mut interval_seconds = None;
        let mut timeout_seconds = None;
        if let Some(healthcheck) = &service.healthcheck {
            if let Some(raw_interval) = &healthcheck.interval {
                let parsed = duration_to_seconds(raw_interval);
                if parsed.is_none() {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticStage::Normalize,
                        format!(
                            "service \"{service_name}\": cannot parse healthcheck interval; value omitted"
                        ),
                    ));
                }
                interval_seconds = parsed;
            }
            if let Some(raw_timeout) = &healthcheck.timeout {
                let parsed = duration_to_seconds(raw_timeout);
                if parsed.is_none() {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticStage::Normalize,
                        format!(
                            "service \"{service_name}\": cannot parse healthcheck timeout; value omitted"
                        ),
                    ));
                }
                timeout_seconds = parsed;
            }
        }
        let healthcheck = match service.healthcheck {
            None => None,
            Some(healthcheck) if healthcheck.disable == Some(true) => None,
            Some(healthcheck) => Some(RawHealthcheck {
                command: match healthcheck.test {
                    None => vec![String::new()],
                    Some(Argv::String(text)) => vec![text],
                    Some(Argv::Array(items)) => items,
                },
                interval_seconds: interval_seconds.unwrap_or(30.0),
                timeout_seconds: timeout_seconds.unwrap_or(5.0),
                retries: healthcheck.retries.unwrap_or(3.0),
            }),
        };

        let build_context = service.build.and_then(|build| build.context);
        let command = service.command.map(|argv| argv_to_vec(argv, true));
        let entrypoint = service.entrypoint.map(|argv| argv_to_vec(argv, false));
        let inferred_web = !ports.is_empty()
            || healthcheck.as_ref().is_some_and(|item| {
                crate::topology::healthcheck_http_path(&item.command).is_some()
            })
            || env
                .get("HEALTHCHECK_PATH")
                .is_some_and(|value| value.trim().starts_with('/'))
            || inbound.contains(&service_name);
        let mut kind = explicit_kind(&labels, &mut diagnostics).unwrap_or(if inferred_web {
            ComputeKind::Web
        } else {
            ComputeKind::Worker
        });
        let mut execution = None;
        if let Some(value) = labels.get("dodeploy.execution") {
            let parsed = match value.trim().to_ascii_lowercase().as_str() {
                "continuous" => Some(crate::ir::ExecutionMode::Continuous),
                "one-shot" => Some(crate::ir::ExecutionMode::OneShot),
                "" => None,
                _ => {
                    diagnostics.push(Diagnostic::warning(
                        DiagnosticStage::Normalize,
                        format!(
                            "service {}: label \"dodeploy.execution\" must be \"continuous\" or \"one-shot\"; ignoring it",
                            serde_json::to_string(&service_name).unwrap_or_default()
                        ),
                    ));
                    None
                }
            };
            if parsed.is_some() {
                let explicit_role = labels
                    .get("dodeploy.role")
                    .is_some_and(|role| role.trim().eq_ignore_ascii_case("web"));
                let explicit_ingress = labels
                    .get("dodeploy.ingress")
                    .is_some_and(|ingress| ingress.trim().eq_ignore_ascii_case("true"))
                    && !labels
                        .get("dodeploy.role")
                        .is_some_and(|role| role.trim().eq_ignore_ascii_case("worker"));
                if explicit_role || explicit_ingress {
                    diagnostics.push(Diagnostic::warning(
                        DiagnosticStage::Normalize,
                        format!(
                            "service {}: label \"dodeploy.execution\" applies only to workers; ignoring it for this web service",
                            serde_json::to_string(&service_name).unwrap_or_default()
                        ),
                    ));
                } else {
                    kind = ComputeKind::Worker;
                    execution = parsed;
                }
            }
        }
        let mut depends_on = service.depends_on;
        for reference in crate::topology::service_refs(&env, &compute_names) {
            if reference.service != service_name && !depends_on.contains(&reference.service) {
                depends_on.push(reference.service);
            }
        }

        compute.push(RawCompute {
            name: service_name.clone(),
            kind,
            image,
            build_context,
            ports,
            cpu,
            memory_mb,
            env,
            secrets,
            command,
            entrypoint,
            healthcheck,
            depends_on,
            execution,
            secret_mounts: service.secret_mounts.clone(),
        });

        for volume in &service.volumes {
            let (source, kind) = match volume {
                ComposeVolume::Short(text) => {
                    (Some(text.split(':').next().unwrap_or(text.as_str())), None)
                }
                ComposeVolume::Long { kind, source, .. } => (source.as_deref(), kind.as_deref()),
            };
            if let Some(source) = source
                && !source.is_empty()
            {
                let warn = kind == Some("bind")
                    || match &volumes {
                        None => true,
                        Some(names) => !names.contains(source),
                    };
                if warn {
                    diagnostics.push(Diagnostic::warning(
                        DiagnosticStage::Normalize,
                        format!(
                            "service \"{service_name}\": volume \"{source}\" is not a named Compose volume; bind mounts are not mapped to cloud storage"
                        ),
                    ));
                }
            }
        }
        for reference in named_volume_refs(&service.volumes) {
            shared_by
                .entry(reference)
                .or_default()
                .push(service_name.clone());
        }
    }

    let storage: Vec<(String, Vec<String>)> = shared_by
        .into_iter()
        .filter(|(name, _)| match &volumes {
            None => false,
            Some(names) => names.contains(name),
        })
        .collect();

    let issues = validate_ir(&name, &compute, &datastores, &storage);
    if !issues.is_empty() {
        diagnostics.push(Diagnostic::error(
            DiagnosticStage::Normalize,
            format!(
                "normalized IR failed validation: {}",
                format_issues(&issues)
            ),
        ));
        return (None, diagnostics);
    }

    let ir = build_ir(name, compute, datastores, storage);
    (Some(ir), diagnostics)
}

fn datastore_diagnostics(
    name: &str,
    service: &ComposeService,
    declared: Option<&IndexSet<String>>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut report = |message: String| {
        diagnostics.push(Diagnostic::manual_requirement(
            DiagnosticStage::Normalize,
            message,
        ));
    };
    let quoted_name = serde_json::to_string(name).unwrap_or_default();

    for (field, value) in [
        ("command", service.command.as_ref()),
        ("entrypoint", service.entrypoint.as_ref()),
    ] {
        let present = match value {
            Some(Argv::String(text)) => !text.trim().is_empty(),
            Some(Argv::Array(items)) => !items.is_empty(),
            None => false,
        };
        if present {
            // Commands can contain passwords; report only the field name.
            report(format!(
                "datastore {quoted_name}: {field} is not transferred to the managed datastore; configure equivalent database parameters or run initialization manually before starting applications"
            ));
        }
    }

    if service.build.is_some() {
        report(format!(
            "datastore {quoted_name}: custom build is not transferred to the managed datastore; reproduce any custom initialization or extensions before starting applications"
        ));
    }

    for volume in &service.volumes {
        let (source, target, kind) = match volume {
            ComposeVolume::Short(text) => {
                let mut parts = text.splitn(3, ':');
                let first = parts.next().unwrap_or("");
                match parts.next() {
                    Some(target) => (Some(first), target, None),
                    None => (None, first, None),
                }
            }
            ComposeVolume::Long {
                kind,
                source,
                target,
            } => (source.as_deref(), target.as_str(), kind.as_deref()),
        };
        let source = source.filter(|source| !source.is_empty());
        let initialization = target.contains("docker-entrypoint-initdb.d")
            || target.contains("/docker-entrypoint-initdb");
        let named = source.is_some_and(|source| {
            declared.is_some_and(|names| names.contains(source))
                && !matches!(kind, Some("bind" | "tmpfs"))
        });
        let standard_data = [
            "/var/lib/postgresql",
            "/var/lib/mysql",
            "/var/lib/mongodb",
            "/bitnami/postgresql",
            "/bitnami/mysql",
            "/bitnami/mariadb",
            "/bitnami/mongodb",
            "/bitnami/redis",
        ]
        .iter()
        .any(|path| target == *path || target.starts_with(&format!("{path}/")))
            || matches!(target, "/data" | "/data/db");

        if !initialization
            && (named
                || (source.is_none()
                    && kind != Some("bind")
                    && kind != Some("tmpfs")
                    && standard_data))
        {
            continue;
        }

        let mount = match source {
            Some(source) => format!("{source}:{target}"),
            None => target.to_string(),
        };
        let mount = serde_json::to_string(&mount).unwrap_or_default();
        if initialization {
            report(format!(
                "datastore {quoted_name}: initialization mount {mount} is not transferred to the managed datastore; run the initialization scripts or database migrations before starting applications"
            ));
        } else {
            report(format!(
                "datastore {quoted_name}: mount {mount} is not transferred to the managed datastore; migrate any required data or configuration before starting applications"
            ));
        }
    }

    for field in &service.additional_mounts {
        report(format!(
            "datastore {quoted_name}: {field} is not transferred to the managed datastore; reproduce any required configuration before starting applications"
        ));
    }
    diagnostics
}

pub(super) fn argv_to_vec(argv: Argv, shell_wrap: bool) -> Vec<String> {
    match argv {
        Argv::Array(items) => items,
        Argv::String(text) => {
            if shell_wrap {
                vec!["sh".to_string(), "-c".to_string(), text]
            } else {
                vec![text]
            }
        }
    }
}

fn datastore_contract(
    engine: DatastoreEngine,
    env: &IndexMap<String, String>,
) -> (Option<String>, Option<String>) {
    let lookup = |names: &[&str]| {
        env.iter()
            .find(|(key, _)| names.contains(&key.as_str()))
            .map(|(_, value)| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    match engine {
        DatastoreEngine::Postgres => {
            let username = lookup(&["POSTGRES_USER"]);
            let database = lookup(&["POSTGRES_DB"]).or_else(|| username.clone());
            (username, database)
        }
        DatastoreEngine::Mysql => (
            lookup(&["MYSQL_USER", "MARIADB_USER"]),
            lookup(&["MYSQL_DATABASE", "MARIADB_DATABASE"]),
        ),
        DatastoreEngine::Mongodb => (
            lookup(&["MONGO_INITDB_ROOT_USERNAME"]),
            lookup(&["MONGO_INITDB_DATABASE"]),
        ),
        DatastoreEngine::Redis | DatastoreEngine::Other => (None, None),
    }
}

fn explicit_kind(
    labels: &IndexMap<String, String>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ComputeKind> {
    let role = labels
        .get("dodeploy.role")
        .map(|value| value.trim().to_ascii_lowercase());
    match role.as_deref() {
        Some("web") => return Some(ComputeKind::Web),
        Some("worker") => return Some(ComputeKind::Worker),
        Some("") | None => {}
        Some(other) => diagnostics.push(Diagnostic::warning(
            DiagnosticStage::Normalize,
            format!(
                "label \"dodeploy.role\" value \"{other}\" is not \"web\" or \"worker\"; ignoring it"
            ),
        )),
    }
    match labels
        .get("dodeploy.ingress")
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("true") => Some(ComputeKind::Web),
        Some("false") => Some(ComputeKind::Worker),
        Some("") | None => None,
        Some(other) => {
            diagnostics.push(Diagnostic::warning(
                DiagnosticStage::Normalize,
                format!(
                    "label \"dodeploy.ingress\" value \"{other}\" is not \"true\" or \"false\"; ignoring it"
                ),
            ));
            None
        }
    }
}

pub(super) fn to_port(
    spec: &ComposePort,
    service_name: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<RawPort> {
    let restrict = |host_ip: &str, diagnostics: &mut Vec<Diagnostic>| {
        diagnostics.push(Diagnostic::warning(
            DiagnosticStage::Normalize,
            format!(
                "service \"{service_name}\": port bound to host IP \"{host_ip}\" is not publicly reachable; generated config keeps it internal"
            ),
        ));
    };

    match spec {
        ComposePort::Long {
            target,
            published,
            protocol,
            host_ip,
        } => {
            if matches!(published, Some(Published::Str(text)) if text.contains('-')) {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": published port range for container port {target} is not supported and was skipped"
                    ),
                ));
                return None;
            }
            if protocol.as_deref() == Some("sctp") {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": SCTP port {target} is not supported and was skipped"
                    ),
                ));
                return None;
            }
            let published = published.as_ref().map(|value| match value {
                Published::Str(text) if text.trim().is_empty() => f64::NAN,
                Published::Str(text) => js_to_number(text),
                Published::Num(number) => *number,
            });
            let valid_host = published.is_some_and(is_js_integer);
            let host_ip = host_ip.as_deref().map(|ip| {
                let trimmed = ip.trim();
                if trimmed.eq_ignore_ascii_case("localhost") {
                    "localhost"
                } else {
                    trimmed
                }
            });
            let restricted = host_ip.is_some_and(|ip| !is_wildcard_host_ip(ip));
            if restricted && valid_host {
                restrict(host_ip.unwrap_or(""), diagnostics);
            }
            Some(RawPort {
                container: f64::from(*target),
                host: if valid_host { published } else { None },
                protocol: if protocol.as_deref() == Some("udp") {
                    Protocol::Udp
                } else {
                    Protocol::Tcp
                },
                public: if restricted { false } else { valid_host },
            })
        }
        ComposePort::Short(text) => {
            let mut raw = text.trim().to_string();
            if raw.contains('-') {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": port range is not supported and was skipped"
                    ),
                ));
                return None;
            }
            let host_ip = if let Some((ip, rest)) = split_leading_host_ip(&raw) {
                raw = rest.to_string();
                Some(ip)
            } else {
                None
            };
            let restricted = host_ip
                .as_deref()
                .is_some_and(|ip| !is_wildcard_host_ip(ip));
            let parts: Vec<&str> = raw.split(':').filter(|part| !part.is_empty()).collect();
            let last = parts.last().copied().unwrap_or("");
            let mut last_parts = last.split('/');
            let container_raw = last_parts.next().unwrap_or("");
            let protocol_raw = last_parts.next();
            let container = js_to_number(container_raw);
            if protocol_raw == Some("sctp") {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": SCTP port is not supported and was skipped"
                    ),
                ));
                return None;
            }
            if !is_js_integer(container) {
                diagnostics.push(Diagnostic::error(
                    DiagnosticStage::Normalize,
                    format!("service \"{service_name}\": cannot parse port; value omitted"),
                ));
                return None;
            }
            let host = if parts.len() > 1 {
                Some(js_to_number(parts[parts.len() - 2]))
            } else {
                None
            };
            let valid_host = host.is_some_and(is_js_integer);
            if restricted && valid_host {
                restrict(host_ip.as_deref().unwrap_or(""), diagnostics);
            }
            Some(RawPort {
                container,
                host: if valid_host { host } else { None },
                protocol: if protocol_raw == Some("udp") {
                    Protocol::Udp
                } else {
                    Protocol::Tcp
                },
                public: if restricted { false } else { valid_host },
            })
        }
    }
}

pub(super) fn is_wildcard_host_ip(ip: &str) -> bool {
    let trimmed = ip.trim();
    if trimmed == "0.0.0.0" {
        return true;
    }
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .parse::<Ipv6Addr>()
        .map(|address| address.is_unspecified())
        .unwrap_or(false)
}

pub(super) fn split_leading_host_ip(raw: &str) -> Option<(String, &str)> {
    if let Some(rest) = raw.strip_prefix('[') {
        let close = rest.find(']')?;
        if close == 0 {
            return None;
        }
        let end = close + 2;
        if raw[end..].starts_with(':') {
            return Some((raw[..end].to_string(), &raw[end + 1..]));
        }
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 10 && bytes[..9].eq_ignore_ascii_case(b"localhost") && bytes[9] == b':' {
        return Some(("localhost".to_string(), &raw[10..]));
    }
    let bytes = raw.as_bytes();
    let mut index = 0;
    for group in 0..4 {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() && index - start < 3 {
            index += 1;
        }
        if index == start || (index < bytes.len() && bytes[index].is_ascii_digit()) {
            return None;
        }
        if group < 3 {
            if index >= bytes.len() || bytes[index] != b'.' {
                return None;
            }
            index += 1;
        } else if index < bytes.len() && bytes[index] == b':' {
            return Some((raw[..index].to_string(), &raw[index + 1..]));
        } else {
            return None;
        }
    }
    None
}

pub(super) fn memory_to_mb(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == 0 {
        return None;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let fraction_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }
    let number_end = index;
    if index >= bytes.len() {
        return None;
    }
    let unit = bytes[index].to_ascii_uppercase();
    if !matches!(unit, b'K' | b'M' | b'G') {
        return None;
    }
    index += 1;
    if index < bytes.len() {
        if bytes[index] == b'B' || bytes[index] == b'b' {
            index += 1;
        } else {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    let value: f64 = trimmed[..number_end].parse().ok()?;
    Some(match unit {
        b'G' => (value * 1024.0).round(),
        b'M' => value.round(),
        _ => (value / 1024.0).round().max(1.0),
    })
}

pub(super) fn duration_to_seconds(raw: &str) -> Option<f64> {
    let mut rest = raw.trim();
    if rest.is_empty() || rest.starts_with('-') {
        return None;
    }
    let mut total = 0.0;
    while !rest.is_empty() {
        let bytes = rest.as_bytes();
        let mut index = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == 0 {
            return None;
        }
        if index < bytes.len() && bytes[index] == b'.' {
            index += 1;
            let fraction_start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if index == fraction_start {
                return None;
            }
        }
        let value: f64 = rest[..index].parse().ok()?;
        let remainder = &rest[index..];
        let (factor, unit_len) = if remainder.starts_with("us") {
            (1.0 / 1_000_000.0, 2)
        } else if remainder.starts_with("ms") {
            (1.0 / 1000.0, 2)
        } else if remainder.starts_with('s') {
            (1.0, 1)
        } else if remainder.starts_with('m') {
            (60.0, 1)
        } else if remainder.starts_with('h') {
            (3600.0, 1)
        } else {
            return None;
        };
        total += value * factor;
        rest = &remainder[unit_len..];
    }
    Some(total.round().max(1.0))
}

pub(super) fn js_to_number(raw: &str) -> f64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    match trimmed {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
                return f64::NAN;
            }
            return parse_radix_f64(digits, radix);
        }
    }
    if !is_js_decimal_literal(trimmed) {
        return f64::NAN;
    }
    if let Ok(value) = trimmed.parse::<f64>() {
        return value;
    }
    let mut normalized = trimmed.to_string();
    if normalized.ends_with('.') {
        normalized.push('0');
    } else {
        let offset = usize::from(normalized.starts_with('+') || normalized.starts_with('-'));
        if normalized[offset..].starts_with('.') {
            normalized.insert(offset, '0');
        }
    }
    normalized.parse::<f64>().unwrap_or(f64::NAN)
}

pub(super) fn parse_radix_f64(digits: &str, radix: u32) -> f64 {
    let mut exact: Option<u128> = Some(0);
    for character in digits.chars() {
        let digit = character.to_digit(radix).expect("validated radix digit");
        if let Some(value) = exact {
            exact = value
                .checked_mul(u128::from(radix))
                .and_then(|value| value.checked_add(u128::from(digit)));
        }
        if exact.is_none() {
            break;
        }
    }
    if let Some(value) = exact {
        return value as f64;
    }
    let mut value = 0.0_f64;
    for character in digits.chars() {
        let digit = character.to_digit(radix).expect("validated radix digit") as f64;
        value = value * f64::from(radix) + digit;
    }
    value
}

pub(super) fn is_js_decimal_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        index += 1;
    }
    let integer_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    let integer_digits = index - integer_start;
    let mut fraction_digits = 0;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let fraction_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        fraction_digits = index - fraction_start;
    }
    if integer_digits == 0 && fraction_digits == 0 {
        return false;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            index += 1;
        }
        let exponent_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == exponent_start {
            return false;
        }
    }
    index == bytes.len()
}

pub(super) fn is_js_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0
}

pub(super) fn datastore_engine(image: &str) -> Option<(DatastoreEngine, Option<String>)> {
    let without_digest = image.split('@').next().unwrap_or(image);
    let name = without_digest.rsplit('/').next().unwrap_or(without_digest);
    let mut parts = name.split(':');
    let base = parts.next().unwrap_or("");
    let tag = parts.next();
    let engine = match base.to_ascii_lowercase().as_str() {
        "postgres" => DatastoreEngine::Postgres,
        "mysql" | "mariadb" => DatastoreEngine::Mysql,
        "redis" => DatastoreEngine::Redis,
        "mongo" | "mongodb" => DatastoreEngine::Mongodb,
        _ => return None,
    };
    Some((engine, tag.map(str::to_string)))
}

pub(super) fn named_volume_refs(volumes: &[ComposeVolume]) -> Vec<String> {
    let mut refs = Vec::new();
    for volume in volumes {
        match volume {
            ComposeVolume::Short(text) => {
                let source = text.split(':').next().unwrap_or("");
                if !source.is_empty() {
                    refs.push(source.to_string());
                }
            }
            ComposeVolume::Long { kind, source, .. } => {
                if kind.as_deref() == Some("volume")
                    && let Some(source) = source
                    && !source.is_empty()
                {
                    refs.push(source.clone());
                }
            }
        }
    }
    refs
}
