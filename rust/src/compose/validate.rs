use super::*;

pub(super) fn validate_compose(root: &Value, issues: &mut Vec<Issue>) -> ComposeFile {
    let mapping = match root {
        Value::Mapping(mapping) => mapping,
        other => {
            issues.push(Issue::new(
                &[],
                format!(
                    "Invalid input: expected object, received {}",
                    type_name(other)
                ),
            ));
            return ComposeFile {
                name: None,
                services: Vec::new(),
                volumes: None,
                secrets: IndexSet::new(),
                external_services: Vec::new(),
            };
        }
    };

    let mut name = None;
    if let Some(value) = mapping.get("name") {
        match expect_string(value) {
            Ok(text) => name = Some(text),
            Err(message) => issues.push(Issue::new(&child(&[], "name"), message)),
        }
    }
    if let Some(value) = mapping.get("version")
        && let Err(message) = expect_string(value)
    {
        issues.push(Issue::new(&child(&[], "version"), message));
    }

    let services_path = child(&[], "services");
    let mut services = Vec::new();
    match mapping.get("services") {
        None => issues.push(Issue::new(
            &services_path,
            "Invalid input: expected record, received undefined",
        )),
        Some(Value::Mapping(service_map)) => {
            if service_map.is_empty() {
                issues.push(Issue::new(
                    &services_path,
                    "compose file must define at least one service",
                ));
            }
            for (raw_name, raw_service) in service_map {
                let Some(service_name) = key_to_string(raw_name) else {
                    issues.push(Issue::new(&services_path, "Invalid input"));
                    continue;
                };
                let path = child(&services_path, &service_name);
                match raw_service {
                    Value::Mapping(service_mapping) => {
                        let service = validate_service(&path, service_mapping, issues);
                        services.push((service_name, service));
                    }
                    other => issues.push(Issue::new(
                        &path,
                        format!(
                            "Invalid input: expected object, received {}",
                            type_name(other)
                        ),
                    )),
                }
            }
        }
        Some(other) => issues.push(Issue::new(
            &services_path,
            format!(
                "Invalid input: expected record, received {}",
                type_name(other)
            ),
        )),
    }

    let mut volumes = None;
    if let Some(value) = mapping.get("volumes") {
        match value {
            Value::Mapping(volume_map) => {
                let mut names = IndexSet::new();
                for (key, _) in volume_map {
                    if let Some(key) = key_to_string(key) {
                        names.insert(key);
                    }
                }
                volumes = Some(names);
            }
            other => issues.push(Issue::new(
                &child(&[], "volumes"),
                format!(
                    "Invalid input: expected record, received {}",
                    type_name(other)
                ),
            )),
        }
    }
    if let Some(value) = mapping.get("networks")
        && !matches!(value, Value::Mapping(_))
    {
        issues.push(Issue::new(
            &child(&[], "networks"),
            format!(
                "Invalid input: expected record, received {}",
                type_name(value)
            ),
        ));
    }

    let secrets = inputs::declared_secrets(root, issues);
    let external_services = dependencies::external(root, issues);
    ComposeFile {
        name,
        services,
        volumes,
        secrets,
        external_services,
    }
}

pub(super) fn validate_service(
    path: &[String],
    mapping: &Mapping,
    issues: &mut Vec<Issue>,
) -> ComposeService {
    let mut image = None;
    if let Some(value) = mapping.get("image") {
        match value {
            Value::String(text) => {
                if text.is_empty() {
                    issues.push(Issue::new(&child(path, "image"), MIN_STRING));
                }
                image = Some(text.clone());
            }
            other => issues.push(Issue::new(
                &child(path, "image"),
                format!(
                    "Invalid input: expected string, received {}",
                    type_name(other)
                ),
            )),
        }
    }

    let build = mapping
        .get("build")
        .and_then(|value| validate_build(path, value, issues));

    let ports = mapping
        .get("ports")
        .map(|value| validate_ports(path, value, issues))
        .unwrap_or_default();
    let expose = mapping
        .get("expose")
        .map(|value| validate_expose(path, value, issues))
        .unwrap_or_default();
    let labels = mapping
        .get("labels")
        .map(|value| validate_labels(path, value, issues))
        .unwrap_or_default();

    let environment = mapping
        .get("environment")
        .map(|value| validate_environment(path, value, issues))
        .unwrap_or_default();

    let volumes = mapping
        .get("volumes")
        .map(|value| validate_volumes(path, value, issues))
        .unwrap_or_default();

    let depends_on = mapping
        .get("depends_on")
        .map(|value| validate_string_list_or_map(path, "depends_on", value, issues))
        .unwrap_or_default();

    let networks = aliases::parse(path, mapping, issues);

    let healthcheck = mapping
        .get("healthcheck")
        .and_then(|value| validate_healthcheck(path, value, issues));

    if let Some(value) = mapping.get("restart")
        && let Err(message) = expect_string(value)
    {
        issues.push(Issue::new(&child(path, "restart"), message));
    }

    let entrypoint = mapping
        .get("entrypoint")
        .and_then(|value| validate_argv(path, "entrypoint", value, issues));
    let command = mapping
        .get("command")
        .and_then(|value| validate_argv(path, "command", value, issues));

    let profiles = mapping
        .get("profiles")
        .map(|value| validate_profiles(path, value, issues))
        .unwrap_or_default();

    let deploy = mapping
        .get("deploy")
        .and_then(|value| validate_deploy(path, value, issues));

    let env_files = inputs::parse_env_files(path, mapping, issues);
    let secret_mounts = inputs::parse_service_secrets(path, mapping, issues);
    let custom_secret_permissions = mapping
        .get("secrets")
        .and_then(Value::as_sequence)
        .is_some_and(|items| {
            items.iter().any(|item| {
                ["uid", "gid", "mode"]
                    .iter()
                    .any(|key| item.get(*key).is_some())
            })
        });

    if image.is_none() && build.is_none() {
        issues.push(Issue::new(
            path,
            "service must define either image or build",
        ));
    }

    ComposeService {
        image,
        build,
        ports,
        expose,
        labels,
        environment,
        volumes,
        depends_on,
        healthcheck,
        command,
        entrypoint,
        profiles,
        deploy,
        additional_mounts: ["configs", "tmpfs", "volumes_from"]
            .into_iter()
            .filter(|field| {
                mapping.get(*field).is_some_and(|value| match value {
                    Value::Null => false,
                    Value::Sequence(items) => !items.is_empty(),
                    Value::Mapping(items) => !items.is_empty(),
                    Value::String(text) => !text.is_empty(),
                    _ => true,
                })
            })
            .map(str::to_string)
            .collect(),
        env_files,
        secret_mounts,
        custom_secret_permissions,
        networks,
    }
}

pub(super) fn validate_build(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Option<BuildSpec> {
    let build_path = child(path, "build");
    match value {
        Value::String(text) => Some(BuildSpec {
            context: Some(text.clone()),
        }),
        Value::Mapping(mapping) => {
            let mut valid = true;
            let mut context = None;
            for field in ["context", "dockerfile", "target"] {
                if let Some(field_value) = mapping.get(field) {
                    match expect_string(field_value) {
                        Ok(text) => {
                            if field == "context" {
                                context = Some(text);
                            }
                        }
                        Err(_) => valid = false,
                    }
                }
            }
            if let Some(args) = mapping.get("args") {
                match args {
                    Value::Mapping(args_map) => {
                        for (key, value) in args_map {
                            let scalar = match value {
                                Value::String(_) | Value::Null | Value::Bool(_) => true,
                                Value::Number(number) => {
                                    number.as_f64().is_some_and(f64::is_finite)
                                }
                                _ => false,
                            };
                            if key_to_string(key).is_none() || !scalar {
                                valid = false;
                            }
                        }
                    }
                    Value::Sequence(sequence) => {
                        for item in sequence {
                            if !matches!(item, Value::String(_)) {
                                valid = false;
                            }
                        }
                    }
                    _ => valid = false,
                }
            }
            if valid {
                Some(BuildSpec {
                    context: Some(context.unwrap_or_else(|| ".".to_string())),
                })
            } else {
                issues.push(Issue::new(&build_path, "Invalid input"));
                None
            }
        }
        _ => {
            issues.push(Issue::new(&build_path, "Invalid input"));
            None
        }
    }
}

pub(super) fn validate_ports(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Vec<ComposePort> {
    validate_port_field(path, "ports", value, issues)
}

pub(super) fn validate_expose(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Vec<ComposePort> {
    validate_port_field(path, "expose", value, issues)
}

fn validate_port_field(
    path: &[String],
    field: &str,
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Vec<ComposePort> {
    let ports_path = child(path, field);
    let sequence = match value {
        Value::Sequence(sequence) => sequence,
        other => {
            issues.push(Issue::new(
                &ports_path,
                format!(
                    "Invalid input: expected array, received {}",
                    type_name(other)
                ),
            ));
            return Vec::new();
        }
    };
    let mut ports = Vec::new();
    for (index, item) in sequence.iter().enumerate() {
        let item_path = child(&ports_path, &index.to_string());
        match item {
            Value::String(text) => ports.push(ComposePort::Short(text.clone())),
            Value::Number(number) => {
                let numeric = number.as_f64().unwrap_or(f64::NAN);
                if !numeric.is_finite() {
                    issues.push(Issue::new(&item_path, "Invalid input"));
                } else {
                    ports.push(ComposePort::Short(number_to_js_string(number)));
                }
            }
            Value::Mapping(mapping) => {
                if mapping
                    .get("target")
                    .and_then(Value::as_str)
                    .is_some_and(crate::validation::unresolved_interpolation)
                {
                    // Interpolation already reported this unresolved port as a manual requirement.
                    continue;
                }
                let target = mapping.get("target").and_then(number_value);
                let Some(target) = target.filter(|value| is_js_integer(*value)) else {
                    issues.push(Issue::new(&item_path, "Invalid input"));
                    continue;
                };
                let target_path = child(&item_path, "target");
                if target > MAX_SAFE_INTEGER {
                    issues.push(Issue::new(&target_path, SAFE_INTEGER_TOO_BIG));
                } else if target < MIN_SAFE_INTEGER {
                    issues.push(Issue::new(&target_path, SAFE_INTEGER_TOO_SMALL));
                }
                if target < 1.0 {
                    issues.push(Issue::new(&target_path, MIN_ONE));
                    continue;
                }
                if target > 65535.0 {
                    issues.push(Issue::new(&target_path, MAX_PORT));
                    continue;
                }
                let mut valid = true;
                let mut published = None;
                if let Some(value) = mapping.get("published") {
                    match value {
                        Value::String(text) => published = Some(Published::Str(text.clone())),
                        Value::Number(number) => {
                            let numeric = number.as_f64().unwrap_or(f64::NAN);
                            if !numeric.is_finite() {
                                valid = false;
                            } else {
                                published = Some(Published::Num(numeric));
                            }
                        }
                        _ => valid = false,
                    }
                }
                let mut protocol = None;
                if let Some(value) = mapping.get("protocol") {
                    match value {
                        Value::String(text) => protocol = Some(text.clone()),
                        _ => valid = false,
                    }
                }
                let mut host_ip = None;
                if let Some(value) = mapping.get("host_ip") {
                    match value {
                        Value::String(text) => host_ip = Some(text.trim().to_string()),
                        _ => valid = false,
                    }
                }
                if valid {
                    ports.push(ComposePort::Long {
                        target: target as u16,
                        published,
                        protocol,
                        host_ip,
                    });
                } else {
                    issues.push(Issue::new(&item_path, "Invalid input"));
                }
            }
            _ => issues.push(Issue::new(&item_path, "Invalid input")),
        }
    }
    ports
}

pub(super) fn validate_environment(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> IndexMap<String, String> {
    validate_key_value_field(path, "environment", value, issues)
}

pub(super) fn validate_labels(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> IndexMap<String, String> {
    validate_key_value_field(path, "labels", value, issues)
}

fn validate_key_value_field(
    path: &[String],
    field: &str,
    value: &Value,
    issues: &mut Vec<Issue>,
) -> IndexMap<String, String> {
    let env_path = child(path, field);
    let mut environment = IndexMap::new();
    match value {
        Value::Mapping(mapping) => {
            for (key, value) in mapping {
                let Some(key) = key_to_string(key) else {
                    issues.push(Issue::new(&env_path, "Invalid input"));
                    return IndexMap::new();
                };
                let Some(text) = value_to_js_string(value) else {
                    issues.push(Issue::new(&env_path, "Invalid input"));
                    return IndexMap::new();
                };
                environment.insert(key, text);
            }
        }
        Value::Sequence(sequence) => {
            for item in sequence {
                let Value::String(entry) = item else {
                    issues.push(Issue::new(&env_path, "Invalid input"));
                    return IndexMap::new();
                };
                if let Some(index) = entry.find('=') {
                    environment.insert(entry[..index].to_string(), entry[index + 1..].to_string());
                } else {
                    environment.insert(entry.clone(), String::new());
                }
            }
        }
        _ => {
            issues.push(Issue::new(&env_path, "Invalid input"));
            return IndexMap::new();
        }
    }
    reorder_js_keys(environment)
}

pub(super) fn validate_volumes(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Vec<ComposeVolume> {
    let volumes_path = child(path, "volumes");
    let sequence = match value {
        Value::Sequence(sequence) => sequence,
        other => {
            issues.push(Issue::new(
                &volumes_path,
                format!(
                    "Invalid input: expected array, received {}",
                    type_name(other)
                ),
            ));
            return Vec::new();
        }
    };
    let mut volumes = Vec::new();
    for (index, item) in sequence.iter().enumerate() {
        let item_path = child(&volumes_path, &index.to_string());
        match item {
            Value::String(text) => volumes.push(ComposeVolume::Short(text.clone())),
            Value::Mapping(mapping) => {
                let target = match mapping.get("target") {
                    Some(Value::String(text)) if !text.is_empty() => text,
                    Some(Value::String(_)) => {
                        issues.push(Issue::new(&child(&item_path, "target"), MIN_STRING));
                        continue;
                    }
                    _ => {
                        issues.push(Issue::new(&item_path, "Invalid input"));
                        continue;
                    }
                };
                let mut valid = true;
                let mut kind = None;
                if let Some(value) = mapping.get("type") {
                    match value {
                        Value::String(text) => kind = Some(text.clone()),
                        _ => valid = false,
                    }
                }
                let mut source = None;
                if let Some(value) = mapping.get("source") {
                    match value {
                        Value::String(text) => source = Some(text.clone()),
                        _ => valid = false,
                    }
                }
                if valid {
                    volumes.push(ComposeVolume::Long {
                        kind,
                        source,
                        target: target.clone(),
                    });
                } else {
                    issues.push(Issue::new(&item_path, "Invalid input"));
                }
            }
            _ => issues.push(Issue::new(&item_path, "Invalid input")),
        }
    }
    volumes
}

pub(super) fn validate_string_list_or_map(
    path: &[String],
    field: &str,
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Vec<String> {
    let field_path = child(path, field);
    match value {
        Value::Sequence(sequence) => {
            let mut items = Vec::new();
            for item in sequence {
                match item {
                    Value::String(text) => items.push(text.clone()),
                    _ => {
                        issues.push(Issue::new(&field_path, "Invalid input"));
                        return Vec::new();
                    }
                }
            }
            items
        }
        Value::Mapping(mapping) => {
            let mut keys = Vec::new();
            for (key, _) in mapping {
                match key_to_string(key) {
                    Some(key) => keys.push(key),
                    None => {
                        issues.push(Issue::new(&field_path, "Invalid input"));
                        return Vec::new();
                    }
                }
            }
            keys
        }
        _ => {
            issues.push(Issue::new(&field_path, "Invalid input"));
            Vec::new()
        }
    }
}

pub(super) fn validate_healthcheck(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Option<HealthcheckSpec> {
    let health_path = child(path, "healthcheck");
    let mapping = match value {
        Value::Mapping(mapping) => mapping,
        other => {
            issues.push(Issue::new(
                &health_path,
                format!(
                    "Invalid input: expected object, received {}",
                    type_name(other)
                ),
            ));
            return None;
        }
    };

    let mut test = None;
    if let Some(value) = mapping.get("test") {
        let test_path = child(&health_path, "test");
        match value {
            Value::String(text) => test = Some(Argv::String(text.clone())),
            Value::Sequence(sequence) if sequence.is_empty() => {
                issues.push(Issue::new(
                    &test_path,
                    "Too small: expected array to have >=1 items",
                ));
            }
            Value::Sequence(sequence) => {
                let mut items = Vec::new();
                let mut valid = true;
                for item in sequence {
                    match item {
                        Value::String(text) => items.push(text.clone()),
                        _ => valid = false,
                    }
                }
                if valid {
                    test = Some(Argv::Array(items));
                } else {
                    issues.push(Issue::new(&test_path, "Invalid input"));
                }
            }
            _ => issues.push(Issue::new(&test_path, "Invalid input")),
        }
    }

    let mut interval = None;
    if let Some(value) = mapping.get("interval") {
        match expect_string(value) {
            Ok(text) => interval = Some(text),
            Err(message) => issues.push(Issue::new(&child(&health_path, "interval"), message)),
        }
    }
    let mut timeout = None;
    if let Some(value) = mapping.get("timeout") {
        match expect_string(value) {
            Ok(text) => timeout = Some(text),
            Err(message) => issues.push(Issue::new(&child(&health_path, "timeout"), message)),
        }
    }
    let mut retries = None;
    if let Some(value) = mapping.get("retries") {
        let retry_path = child(&health_path, "retries");
        match expect_number(value) {
            Err(message) => issues.push(Issue::new(&retry_path, message)),
            Ok(number) => {
                if !is_js_integer(number) {
                    issues.push(Issue::new(
                        &retry_path,
                        "Invalid input: expected int, received number",
                    ));
                } else {
                    let mut valid_retries = true;
                    if number > MAX_SAFE_INTEGER {
                        issues.push(Issue::new(&retry_path, SAFE_INTEGER_TOO_BIG));
                        valid_retries = false;
                    } else if number < MIN_SAFE_INTEGER {
                        issues.push(Issue::new(&retry_path, SAFE_INTEGER_TOO_SMALL));
                        valid_retries = false;
                    }
                    if number < 1.0 {
                        issues.push(Issue::new(&retry_path, MIN_ONE));
                        valid_retries = false;
                    }
                    if valid_retries {
                        retries = Some(number);
                    }
                }
            }
        }
    }
    let mut disable = None;
    if let Some(value) = mapping.get("disable") {
        match value {
            Value::Bool(flag) => disable = Some(*flag),
            other => issues.push(Issue::new(
                &child(&health_path, "disable"),
                format!(
                    "Invalid input: expected boolean, received {}",
                    type_name(other)
                ),
            )),
        }
    }

    Some(HealthcheckSpec {
        test,
        interval,
        timeout,
        retries,
        disable,
    })
}

pub(super) fn validate_argv(
    path: &[String],
    field: &str,
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Option<Argv> {
    let field_path = child(path, field);
    match value {
        Value::String(text) => Some(Argv::String(text.clone())),
        Value::Sequence(sequence) => {
            let mut items = Vec::new();
            for item in sequence {
                match item {
                    Value::String(text) => items.push(text.clone()),
                    _ => {
                        issues.push(Issue::new(&field_path, "Invalid input"));
                        return None;
                    }
                }
            }
            Some(Argv::Array(items))
        }
        _ => {
            issues.push(Issue::new(&field_path, "Invalid input"));
            None
        }
    }
}

pub(super) fn validate_profiles(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Vec<String> {
    let profiles_path = child(path, "profiles");
    let sequence = match value {
        Value::Sequence(sequence) => sequence,
        other => {
            issues.push(Issue::new(
                &profiles_path,
                format!(
                    "Invalid input: expected array, received {}",
                    type_name(other)
                ),
            ));
            return Vec::new();
        }
    };
    let mut profiles = Vec::new();
    for (index, item) in sequence.iter().enumerate() {
        match expect_string(item) {
            Ok(text) => profiles.push(text),
            Err(message) => issues.push(Issue::new(
                &child(&profiles_path, &index.to_string()),
                message,
            )),
        }
    }
    profiles
}

pub(super) fn validate_deploy(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> Option<DeploySpec> {
    let deploy_path = child(path, "deploy");
    let mapping = match value {
        Value::Mapping(mapping) => mapping,
        other => {
            issues.push(Issue::new(
                &deploy_path,
                format!(
                    "Invalid input: expected object, received {}",
                    type_name(other)
                ),
            ));
            return None;
        }
    };
    let mut cpus = None;
    let mut memory = None;
    let Some(resources) = mapping.get("resources") else {
        return Some(DeploySpec { cpus, memory });
    };
    let resources_path = child(&deploy_path, "resources");
    let resources_mapping = match resources {
        Value::Mapping(mapping) => mapping,
        other => {
            issues.push(Issue::new(
                &resources_path,
                format!(
                    "Invalid input: expected object, received {}",
                    type_name(other)
                ),
            ));
            return Some(DeploySpec { cpus, memory });
        }
    };
    let Some(limits) = resources_mapping.get("limits") else {
        return Some(DeploySpec { cpus, memory });
    };
    let limits_path = child(&resources_path, "limits");
    let limits_mapping = match limits {
        Value::Mapping(mapping) => mapping,
        other => {
            issues.push(Issue::new(
                &limits_path,
                format!(
                    "Invalid input: expected object, received {}",
                    type_name(other)
                ),
            ));
            return Some(DeploySpec { cpus, memory });
        }
    };
    if let Some(value) = limits_mapping.get("cpus") {
        let cpus_path = child(&limits_path, "cpus");
        match value {
            Value::String(text) => cpus = Some(CpuValue::Str(text.clone())),
            Value::Number(number) => {
                let numeric = number.as_f64().unwrap_or(f64::NAN);
                if !numeric.is_finite() {
                    issues.push(Issue::new(&cpus_path, "Invalid input"));
                } else {
                    cpus = Some(CpuValue::Num(numeric));
                }
            }
            _ => issues.push(Issue::new(&cpus_path, "Invalid input")),
        }
    }
    if let Some(value) = limits_mapping.get("memory") {
        match expect_string(value) {
            Ok(text) => memory = Some(text),
            Err(message) => issues.push(Issue::new(&child(&limits_path, "memory"), message)),
        }
    }
    Some(DeploySpec { cpus, memory })
}
