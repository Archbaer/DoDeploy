use crate::ir::{
    ComputeKind, ComputeUnit, Datastore, DatastoreEngine, Diagnostic, DiagnosticStage, Healthcheck,
    Meta, NetworkIR, Port, ProjectIR, Protocol, Source, StorageKind, StorageNode,
};
use std::net::Ipv6Addr;

use indexmap::{IndexMap, IndexSet};
use yaml_serde::{Mapping, Number, Value};

const MIN_STRING: &str = "Too small: expected string to have >=1 characters";
const MIN_ONE: &str = "Too small: expected number to be >=1";
const MAX_PORT: &str = "Too big: expected number to be <=65535";
const POSITIVE: &str = "Too small: expected number to be >0";
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const MIN_SAFE_INTEGER: f64 = -9_007_199_254_740_991.0;
const SAFE_INTEGER_TOO_BIG: &str = "Too big: expected int to be <=9007199254740991";
const SAFE_INTEGER_TOO_SMALL: &str = "Too small: expected int to be >=-9007199254740991";
const MAX_U32: f64 = 4_294_967_295.0;

pub struct Normalized {
    pub ir: ProjectIR,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn normalize_source(content: &str) -> Result<Normalized, Vec<Diagnostic>> {
    let mut document: Value = yaml_serde::from_str(content)
        .map_err(|error| vec![parse_error(format!("invalid YAML: {error}"))])?;
    document
        .apply_merge()
        .map_err(|error| vec![parse_error(format!("invalid YAML: {error}"))])?;

    let mut issues = Vec::new();
    let compose = validate_compose(&document, &mut issues);
    if !issues.is_empty() {
        return Err(vec![parse_error(format!(
            "not a valid compose file — {}",
            format_issues(&issues)
        ))]);
    }

    let (ir, diagnostics) = normalize_compose(compose);
    match ir {
        Some(ir) => Ok(Normalized { ir, diagnostics }),
        None => Err(diagnostics),
    }
}

fn parse_error(message: String) -> Diagnostic {
    Diagnostic::error(DiagnosticStage::Parse, message)
}

struct Issue {
    path: Vec<String>,
    message: String,
}

impl Issue {
    fn new(path: &[String], message: impl Into<String>) -> Self {
        Self {
            path: path.to_vec(),
            message: message.into(),
        }
    }
}

fn format_issues(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(|issue| {
            let path = if issue.path.is_empty() {
                "(root)".to_string()
            } else {
                issue.path.join(".")
            };
            format!("{path}: {}", issue.message)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn child(path: &[String], key: &str) -> Vec<String> {
    let mut next = path.to_vec();
    next.push(key.to_string());
    next
}

fn non_finite_label(value: f64) -> Option<&'static str> {
    if value.is_nan() {
        Some("NaN")
    } else if value == f64::INFINITY {
        Some("Infinity")
    } else if value == f64::NEG_INFINITY {
        Some("-Infinity")
    } else {
        None
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) => {
            non_finite_label(number.as_f64().unwrap_or(f64::NAN)).unwrap_or("number")
        }
        Value::String(_) => "string",
        Value::Sequence(_) => "array",
        Value::Mapping(_) => "object",
        Value::Tagged(tagged) => type_name(&tagged.value),
    }
}

fn expect_string(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => Err(format!(
            "Invalid input: expected string, received {}",
            type_name(value)
        )),
    }
}

fn expect_number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(number) => match number.as_f64() {
            Some(number) if number.is_finite() => Ok(number),
            Some(number) => Err(format!(
                "Invalid input: expected number, received {}",
                non_finite_label(number).unwrap_or("number")
            )),
            None => Err(format!(
                "Invalid input: expected number, received {}",
                type_name(value)
            )),
        },
        _ => Err(format!(
            "Invalid input: expected number, received {}",
            type_name(value)
        )),
    }
}

fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        _ => None,
    }
}

fn key_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number_to_js_string(number)),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn number_to_js_string(number: &Number) -> String {
    f64_to_js_string(number.as_f64().unwrap_or(f64::NAN))
}

fn f64_to_js_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == f64::INFINITY {
        return "Infinity".to_string();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let absolute = value.abs();
    let exponential = format!("{absolute:e}");
    let (mantissa, exponent_text) = exponential
        .split_once('e')
        .expect("exponential float formatting contains an exponent");
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();
    let exponent: i32 = exponent_text.parse().expect("valid float exponent");
    let digit_count = digits.len() as i32;
    let point_position = exponent + 1;
    let body = if digit_count <= point_position && point_position <= 21 {
        let mut text = digits;
        text.extend(std::iter::repeat_n(
            '0',
            (point_position - digit_count) as usize,
        ));
        text
    } else if 0 < point_position && point_position <= 21 {
        let split = point_position as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    } else if -6 < point_position && point_position <= 0 {
        let zeros = (-point_position) as usize;
        format!("0.{}{}", "0".repeat(zeros), digits)
    } else {
        let exponent_sign = if exponent >= 0 { "+" } else { "-" };
        let exponent_absolute = exponent.abs();
        if digits.len() == 1 {
            format!("{}e{}{}", digits, exponent_sign, exponent_absolute)
        } else {
            format!(
                "{}.{}e{}{}",
                &digits[..1],
                &digits[1..],
                exponent_sign,
                exponent_absolute
            )
        }
    };
    format!("{sign}{body}")
}

fn value_to_js_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => {
            let numeric = number.as_f64()?;
            if numeric.is_finite() {
                Some(f64_to_js_string(numeric))
            } else {
                None
            }
        }
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn js_object_key_is_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 {
        return None;
    }
    if key.len() > 1 && key.starts_with('0') {
        return None;
    }
    if !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u64 = key.parse().ok()?;
    if value <= 4_294_967_294 {
        Some(value as u32)
    } else {
        None
    }
}

fn reorder_js_keys(map: IndexMap<String, String>) -> IndexMap<String, String> {
    let mut indexed = Vec::new();
    let mut others = Vec::new();
    for (key, value) in map {
        if let Some(index) = js_object_key_is_index(&key) {
            indexed.push((index, key, value));
        } else {
            others.push((key, value));
        }
    }
    indexed.sort_by_key(|(index, _, _)| *index);
    let mut ordered = IndexMap::with_capacity(indexed.len() + others.len());
    for (_, key, value) in indexed {
        ordered.insert(key, value);
    }
    for (key, value) in others {
        ordered.insert(key, value);
    }
    ordered
}

struct ComposeFile {
    name: Option<String>,
    services: Vec<(String, ComposeService)>,
    volumes: Option<IndexSet<String>>,
}

struct ComposeService {
    image: Option<String>,
    build: Option<BuildSpec>,
    ports: Vec<ComposePort>,
    environment: IndexMap<String, String>,
    volumes: Vec<ComposeVolume>,
    depends_on: Vec<String>,
    healthcheck: Option<HealthcheckSpec>,
    command: Option<Argv>,
    entrypoint: Option<Argv>,
    profiles: Vec<String>,
    deploy: Option<DeploySpec>,
}

struct BuildSpec {
    context: Option<String>,
}

enum Argv {
    String(String),
    Array(Vec<String>),
}

enum ComposePort {
    Short(String),
    Long {
        target: u16,
        published: Option<Published>,
        protocol: Option<String>,
        host_ip: Option<String>,
    },
}

enum Published {
    Str(String),
    Num(f64),
}

enum ComposeVolume {
    Short(String),
    Long {
        kind: Option<String>,
        source: Option<String>,
    },
}

struct HealthcheckSpec {
    test: Option<Argv>,
    interval: Option<String>,
    timeout: Option<String>,
    retries: Option<f64>,
    disable: Option<bool>,
}

struct DeploySpec {
    cpus: Option<CpuValue>,
    memory: Option<String>,
}

enum CpuValue {
    Str(String),
    Num(f64),
}

fn validate_compose(root: &Value, issues: &mut Vec<Issue>) -> ComposeFile {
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

    ComposeFile {
        name,
        services,
        volumes,
    }
}

fn validate_service(path: &[String], mapping: &Mapping, issues: &mut Vec<Issue>) -> ComposeService {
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

    if let Some(value) = mapping.get("networks") {
        validate_string_list_or_map(path, "networks", value, issues);
    }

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
        environment,
        volumes,
        depends_on,
        healthcheck,
        command,
        entrypoint,
        profiles,
        deploy,
    }
}

fn validate_build(path: &[String], value: &Value, issues: &mut Vec<Issue>) -> Option<BuildSpec> {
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

fn validate_ports(path: &[String], value: &Value, issues: &mut Vec<Issue>) -> Vec<ComposePort> {
    let ports_path = child(path, "ports");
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

fn validate_environment(
    path: &[String],
    value: &Value,
    issues: &mut Vec<Issue>,
) -> IndexMap<String, String> {
    let env_path = child(path, "environment");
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

fn validate_volumes(path: &[String], value: &Value, issues: &mut Vec<Issue>) -> Vec<ComposeVolume> {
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
                let _ = target;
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
                    volumes.push(ComposeVolume::Long { kind, source });
                } else {
                    issues.push(Issue::new(&item_path, "Invalid input"));
                }
            }
            _ => issues.push(Issue::new(&item_path, "Invalid input")),
        }
    }
    volumes
}

fn validate_string_list_or_map(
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

fn validate_healthcheck(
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

fn validate_argv(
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

fn validate_profiles(path: &[String], value: &Value, issues: &mut Vec<Issue>) -> Vec<String> {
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

fn validate_deploy(path: &[String], value: &Value, issues: &mut Vec<Issue>) -> Option<DeploySpec> {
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

struct RawCompute {
    name: String,
    kind: ComputeKind,
    image: Option<String>,
    build_context: Option<String>,
    ports: Vec<RawPort>,
    cpu: Option<f64>,
    memory_mb: Option<f64>,
    env: IndexMap<String, String>,
    secrets: Vec<String>,
    command: Option<Vec<String>>,
    entrypoint: Option<Vec<String>>,
    healthcheck: Option<RawHealthcheck>,
    depends_on: Vec<String>,
}

struct RawPort {
    container: f64,
    host: Option<f64>,
    protocol: Protocol,
    public: bool,
}

struct RawHealthcheck {
    command: Vec<String>,
    interval_seconds: f64,
    timeout_seconds: f64,
    retries: f64,
}

struct RawDatastore {
    name: String,
    engine: DatastoreEngine,
    version: Option<String>,
}

fn normalize_compose(compose: ComposeFile) -> (Option<ProjectIR>, Vec<Diagnostic>) {
    let ComposeFile {
        name,
        services,
        volumes,
    } = compose;
    let mut diagnostics = Vec::new();
    let mut compute = Vec::new();
    let mut datastores = Vec::new();
    let mut shared_by: IndexMap<String, Vec<String>> = IndexMap::new();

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

        let image = service.image;
        if let Some(image_value) = &image
            && let Some((engine, version)) = datastore_engine(image_value)
        {
            datastores.push(RawDatastore {
                name: service_name,
                engine,
                version,
            });
            continue;
        }

        let env = service.environment;
        let secrets = env
            .keys()
            .filter(|key| is_secret_key(key))
            .cloned()
            .collect();
        let mut ports = Vec::new();
        for spec in &service.ports {
            if let Some(port) = to_port(spec, &service_name, &mut diagnostics) {
                ports.push(port);
            }
        }

        let mut memory_mb = None;
        if let Some(limits) = &service.deploy
            && let Some(raw_memory) = &limits.memory
        {
            let parsed = memory_to_mb(raw_memory);
            if parsed.is_none() {
                diagnostics.push(Diagnostic::warning(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": cannot parse memory limit \"{raw_memory}\""
                    ),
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
                    diagnostics.push(Diagnostic::warning(
                        DiagnosticStage::Normalize,
                        format!(
                            "service \"{service_name}\": cannot parse healthcheck interval \"{raw_interval}\"; using default 30s"
                        ),
                    ));
                }
                interval_seconds = parsed;
            }
            if let Some(raw_timeout) = &healthcheck.timeout {
                let parsed = duration_to_seconds(raw_timeout);
                if parsed.is_none() {
                    diagnostics.push(Diagnostic::warning(
                        DiagnosticStage::Normalize,
                        format!(
                            "service \"{service_name}\": cannot parse healthcheck timeout \"{raw_timeout}\"; using default 5s"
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
        let kind = if ports.iter().any(|port| port.public) {
            ComputeKind::Web
        } else {
            ComputeKind::Worker
        };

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
            depends_on: service.depends_on,
        });

        for volume in &service.volumes {
            let (source, kind) = match volume {
                ComposeVolume::Short(text) => {
                    (Some(text.split(':').next().unwrap_or(text.as_str())), None)
                }
                ComposeVolume::Long { kind, source } => (source.as_deref(), kind.as_deref()),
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

fn argv_to_vec(argv: Argv, shell_wrap: bool) -> Vec<String> {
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

fn is_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    ["PASS", "SECRET", "TOKEN", "KEY", "URL", "CRED"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn to_port(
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
            let published = published.as_ref().map(|value| match value {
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
                diagnostics.push(Diagnostic::warning(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": port range \"{raw}\" is not supported and was skipped"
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
            if !is_js_integer(container) {
                diagnostics.push(Diagnostic::warning(
                    DiagnosticStage::Normalize,
                    format!(
                        "service \"{service_name}\": cannot parse port \"{raw}\" and skipped it"
                    ),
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

fn is_wildcard_host_ip(ip: &str) -> bool {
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

fn split_leading_host_ip(raw: &str) -> Option<(String, &str)> {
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

fn memory_to_mb(raw: &str) -> Option<f64> {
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

fn duration_to_seconds(raw: &str) -> Option<f64> {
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

fn js_to_number(raw: &str) -> f64 {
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

fn parse_radix_f64(digits: &str, radix: u32) -> f64 {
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

fn is_js_decimal_literal(text: &str) -> bool {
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

fn is_js_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0
}

fn datastore_engine(image: &str) -> Option<(DatastoreEngine, Option<String>)> {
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

fn named_volume_refs(volumes: &[ComposeVolume]) -> Vec<String> {
    let mut refs = Vec::new();
    for volume in volumes {
        match volume {
            ComposeVolume::Short(text) => {
                let source = text.split(':').next().unwrap_or("");
                if !source.is_empty() {
                    refs.push(source.to_string());
                }
            }
            ComposeVolume::Long { kind, source } => {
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

fn validate_ir(
    name: &Option<String>,
    compute: &[RawCompute],
    datastores: &[RawDatastore],
    storage: &[(String, Vec<String>)],
) -> Vec<Issue> {
    let mut issues = Vec::new();

    let meta_name = name.clone().unwrap_or_else(|| "app".to_string());
    if meta_name.is_empty() {
        issues.push(Issue::new(
            &["meta".to_string(), "name".to_string()],
            MIN_STRING,
        ));
    }

    for (index, unit) in compute.iter().enumerate() {
        let base = vec!["compute".to_string(), index.to_string()];
        if unit.name.is_empty() {
            issues.push(Issue::new(&child(&base, "name"), MIN_STRING));
        }
        if let Some(context) = &unit.build_context
            && context.is_empty()
        {
            issues.push(Issue::new(&child(&base, "buildContext"), MIN_STRING));
        }
        let ports_base = child(&base, "ports");
        for (port_index, port) in unit.ports.iter().enumerate() {
            let port_base = child(&ports_base, &port_index.to_string());
            validate_port_number(port.container, &child(&port_base, "container"), &mut issues);
            if let Some(host) = port.host {
                validate_port_number(host, &child(&port_base, "host"), &mut issues);
            }
        }
        if let Some(cpu) = unit.cpu {
            let cpu_path = child(&base, "cpu");
            if let Some(label) = non_finite_label(cpu) {
                issues.push(Issue::new(
                    &cpu_path,
                    format!("Invalid input: expected number, received {label}"),
                ));
            } else if cpu <= 0.0 {
                issues.push(Issue::new(&cpu_path, POSITIVE));
            }
        }
        if let Some(memory) = unit.memory_mb {
            let memory_path = child(&base, "memoryMb");
            if !push_integer_issue(memory, &memory_path, &mut issues) {
                push_safe_integer_issue(memory, &memory_path, &mut issues);
                if memory <= 0.0 {
                    issues.push(Issue::new(&memory_path, POSITIVE));
                }
            }
        }
        if let Some(healthcheck) = &unit.healthcheck {
            let health_path = child(&base, "healthcheck");
            if healthcheck.command.is_empty() {
                issues.push(Issue::new(
                    &child(&health_path, "command"),
                    "Too small: expected array to have >=1 items",
                ));
            }
            validate_duration_field(
                healthcheck.interval_seconds,
                &child(&health_path, "intervalSeconds"),
                &mut issues,
            );
            validate_duration_field(
                healthcheck.timeout_seconds,
                &child(&health_path, "timeoutSeconds"),
                &mut issues,
            );
            validate_retries_field(
                healthcheck.retries,
                &child(&health_path, "retries"),
                &mut issues,
            );
        }
    }

    for (index, datastore) in datastores.iter().enumerate() {
        if datastore.name.is_empty() {
            issues.push(Issue::new(
                &[
                    "datastores".to_string(),
                    index.to_string(),
                    "name".to_string(),
                ],
                MIN_STRING,
            ));
        }
    }

    for (index, (name, _)) in storage.iter().enumerate() {
        if name.is_empty() {
            issues.push(Issue::new(
                &["storage".to_string(), index.to_string(), "name".to_string()],
                MIN_STRING,
            ));
        }
    }

    let rules = raw_security_rules(compute, datastores);
    for (index, (from, to, port)) in rules.iter().enumerate() {
        let base = vec![
            "network".to_string(),
            "securityGroupRules".to_string(),
            index.to_string(),
        ];
        if from.is_empty() {
            issues.push(Issue::new(&child(&base, "from"), MIN_STRING));
        }
        if to.is_empty() {
            issues.push(Issue::new(&child(&base, "to"), MIN_STRING));
        }
        validate_port_number(*port, &child(&base, "port"), &mut issues);
    }

    issues
}

fn push_integer_issue(value: f64, path: &[String], issues: &mut Vec<Issue>) -> bool {
    if let Some(label) = non_finite_label(value) {
        issues.push(Issue::new(
            path,
            format!("Invalid input: expected number, received {label}"),
        ));
        return true;
    }
    if !is_js_integer(value) {
        issues.push(Issue::new(
            path,
            "Invalid input: expected int, received number",
        ));
        return true;
    }
    false
}

fn push_safe_integer_issue(value: f64, path: &[String], issues: &mut Vec<Issue>) -> bool {
    if value > MAX_SAFE_INTEGER {
        issues.push(Issue::new(path, SAFE_INTEGER_TOO_BIG));
        true
    } else if value < MIN_SAFE_INTEGER {
        issues.push(Issue::new(path, SAFE_INTEGER_TOO_SMALL));
        true
    } else {
        false
    }
}

fn validate_port_number(value: f64, path: &[String], issues: &mut Vec<Issue>) {
    if push_integer_issue(value, path, issues) {
        return;
    }
    push_safe_integer_issue(value, path, issues);
    if value < 1.0 {
        issues.push(Issue::new(path, MIN_ONE));
    } else if value > 65535.0 {
        issues.push(Issue::new(path, MAX_PORT));
    }
}

fn validate_duration_field(value: f64, path: &[String], issues: &mut Vec<Issue>) {
    if push_integer_issue(value, path, issues) {
        return;
    }
    push_safe_integer_issue(value, path, issues);
    if value <= 0.0 {
        issues.push(Issue::new(path, POSITIVE));
    } else if value > MAX_U32 && value <= MAX_SAFE_INTEGER {
        issues.push(Issue::new(
            path,
            "Too big: expected number to be <=4294967295",
        ));
    }
}

fn validate_retries_field(value: f64, path: &[String], issues: &mut Vec<Issue>) {
    if push_integer_issue(value, path, issues) {
        return;
    }
    push_safe_integer_issue(value, path, issues);
    if value < 1.0 {
        issues.push(Issue::new(path, MIN_ONE));
    } else if value > MAX_U32 && value <= MAX_SAFE_INTEGER {
        issues.push(Issue::new(
            path,
            "Too big: expected number to be <=4294967295",
        ));
    }
}

fn engine_port(engine: DatastoreEngine) -> Option<f64> {
    match engine {
        DatastoreEngine::Postgres => Some(5432.0),
        DatastoreEngine::Mysql => Some(3306.0),
        DatastoreEngine::Redis => Some(6379.0),
        DatastoreEngine::Mongodb => Some(27017.0),
        DatastoreEngine::Other => None,
    }
}

fn raw_security_rules(
    compute: &[RawCompute],
    datastores: &[RawDatastore],
) -> Vec<(String, String, f64)> {
    let mut rules = Vec::new();
    for unit in compute {
        for dependency in &unit.depends_on {
            let port = if let Some(datastore) = datastores
                .iter()
                .find(|datastore| datastore.name == *dependency)
            {
                engine_port(datastore.engine)
            } else {
                compute
                    .iter()
                    .find(|candidate| candidate.name == *dependency)
                    .and_then(|candidate| candidate.ports.first())
                    .map(|port| port.container)
            };
            if let Some(port) = port {
                rules.push((unit.name.clone(), dependency.clone(), port));
            }
        }
    }
    rules
}

fn build_ir(
    name: Option<String>,
    compute: Vec<RawCompute>,
    datastores: Vec<RawDatastore>,
    storage: Vec<(String, Vec<String>)>,
) -> ProjectIR {
    let meta = Meta::new(name.unwrap_or_else(|| "app".to_string()), Source::Compose);
    let compute: Vec<ComputeUnit> = compute
        .into_iter()
        .map(|unit| ComputeUnit {
            name: unit.name,
            source: Source::Compose,
            kind: unit.kind,
            target: None,
            image: unit.image,
            build_context: unit.build_context,
            ports: unit
                .ports
                .into_iter()
                .map(|port| Port {
                    container: port.container as u16,
                    host: port.host.map(|host| host as u16),
                    protocol: port.protocol,
                    public: port.public,
                })
                .collect(),
            cpu: unit.cpu,
            memory_mb: unit.memory_mb.map(|memory| memory as u64),
            env: unit.env,
            secrets: unit.secrets,
            command: unit.command,
            entrypoint: unit.entrypoint,
            healthcheck: unit.healthcheck.map(|healthcheck| Healthcheck {
                command: healthcheck.command,
                interval_seconds: healthcheck.interval_seconds as u32,
                timeout_seconds: healthcheck.timeout_seconds as u32,
                retries: healthcheck.retries as u32,
            }),
            depends_on: unit.depends_on,
        })
        .collect();
    let datastores: Vec<Datastore> = datastores
        .into_iter()
        .map(|datastore| Datastore {
            name: datastore.name,
            engine: datastore.engine,
            version: datastore.version,
            detected: true,
        })
        .collect();
    let storage: Vec<StorageNode> = storage
        .into_iter()
        .map(|(name, shared_by)| StorageNode {
            name,
            kind: StorageKind::SharedVolume,
            source: Source::Compose,
            shared_by,
            size_gb: None,
        })
        .collect();
    let network = NetworkIR::derive(&compute, &datastores, &storage);
    ProjectIR {
        meta,
        compute,
        datastores,
        storage,
        network,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{
        ComputeKind, DiagnosticSeverity, DiagnosticStage, LoadBalancer, Protocol, Source,
    };

    #[test]
    fn single_web_fixture() {
        let normalized =
            normalize_source(include_str!("../../tests/compose/fixtures/single-web.yaml")).unwrap();
        assert_eq!(normalized.ir.meta.name, "l1-web");
        assert_eq!(normalized.ir.meta.source, Source::Compose);
        assert_eq!(normalized.ir.compute.len(), 1);
        let web = &normalized.ir.compute[0];
        assert_eq!(web.name, "web");
        assert_eq!(web.kind, ComputeKind::Web);
        assert_eq!(web.image.as_deref(), Some("nginx:1.27-alpine"));
        assert_eq!(
            web.ports,
            vec![Port {
                container: 80,
                host: Some(8080),
                protocol: Protocol::Tcp,
                public: true,
            }]
        );
        assert!(normalized.ir.network.public_ingress);
        assert_eq!(
            normalized.ir.network.load_balancer,
            LoadBalancer::Application
        );
        assert!(normalized.diagnostics.is_empty());
    }

    #[test]
    fn anchors_profiles_merge_and_warning() {
        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/anchors-profiles.yaml"
        ))
        .unwrap();
        assert_eq!(normalized.ir.meta.name, "profiles");
        assert_eq!(normalized.ir.compute.len(), 1);
        let web = &normalized.ir.compute[0];
        assert_eq!(web.name, "web");
        assert_eq!(web.image.as_deref(), Some("nginx:1.27"));
        assert_eq!(web.ports[0].host, Some(8080));
        assert_eq!(normalized.diagnostics.len(), 1);
        assert_eq!(
            normalized.diagnostics[0].message,
            "service \"debug\" has profiles [debug] and is ignored; only default-profile services are deployed"
        );
        assert_eq!(normalized.diagnostics[0].stage, DiagnosticStage::Normalize);
        assert_eq!(
            normalized.diagnostics[0].severity,
            DiagnosticSeverity::Warning
        );
    }

    #[test]
    fn multi_network_and_multiple_datastores() {
        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/multi-network.yaml"
        ))
        .unwrap();
        assert_eq!(normalized.ir.meta.name, "app");
        let names: Vec<&str> = normalized
            .ir
            .compute
            .iter()
            .map(|unit| unit.name.as_str())
            .collect();
        assert_eq!(names, vec!["frontend", "backend"]);
        assert_eq!(normalized.ir.compute[0].kind, ComputeKind::Web);
        assert_eq!(normalized.ir.compute[1].kind, ComputeKind::Worker);
        assert!(normalized.diagnostics.is_empty());

        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/multiple-datastores.yaml"
        ))
        .unwrap();
        assert_eq!(normalized.ir.meta.name, "data-stack");
        assert_eq!(normalized.ir.compute.len(), 1);
        assert_eq!(normalized.ir.compute[0].name, "api");
        assert_eq!(
            normalized
                .ir
                .datastores
                .iter()
                .map(|entry| (entry.name.as_str(), entry.engine, entry.version.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("pg", DatastoreEngine::Postgres, Some("16")),
                ("mysql", DatastoreEngine::Mysql, Some("8.0")),
                ("cache", DatastoreEngine::Redis, Some("7")),
            ]
        );
        let rules = &normalized.ir.network.security_group_rules;
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].from, "api");
        assert_eq!(rules[0].to, "pg");
        assert_eq!(rules[0].port, 5432);
        assert_eq!(rules[1].port, 3306);
        assert_eq!(rules[2].port, 6379);
        assert!(normalized.ir.network.service_discovery);
    }

    #[test]
    fn edge_port_forms_volumes_and_env() {
        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/edge/port-forms.yaml"
        ))
        .unwrap();
        assert_eq!(normalized.ir.meta.name, "ports");
        let ports = &normalized.ir.compute[0].ports;
        assert_eq!(ports.len(), 3);
        assert_eq!(
            (ports[0].container, ports[0].host, ports[0].public),
            (80, Some(8080), true)
        );
        assert_eq!(
            (ports[1].container, ports[1].host, ports[1].public),
            (90, Some(9090), false)
        );
        assert_eq!(
            (ports[2].container, ports[2].host, ports[2].public),
            (80, None, false)
        );
        assert_eq!(normalized.diagnostics.len(), 1);
        assert_eq!(
            normalized.diagnostics[0].message,
            "service \"app\": port bound to host IP \"127.0.0.1\" is not publicly reachable; generated config keeps it internal"
        );

        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/edge/volume-forms.yaml"
        ))
        .unwrap();
        assert_eq!(normalized.ir.meta.name, "volume-forms");
        assert_eq!(normalized.ir.storage.len(), 1);
        assert_eq!(normalized.ir.storage[0].name, "named");
        assert_eq!(normalized.ir.storage[0].shared_by, vec!["app"]);
        assert_eq!(
            normalized
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.as_str())
                .collect::<Vec<_>>(),
            vec![
                "service \"app\": volume \"./host\" is not a named Compose volume; bind mounts are not mapped to cloud storage",
                "service \"app\": volume \"/scratch\" is not a named Compose volume; bind mounts are not mapped to cloud storage",
            ]
        );

        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/edge/env-shapes.yaml"
        ))
        .unwrap();
        let env = &normalized.ir.compute[0].env;
        assert_eq!(
            env.iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect::<Vec<_>>(),
            vec![("A", "one=two"), ("EMPTY", ""), ("BARE", "")]
        );
    }

    #[test]
    fn invalid_shape_returns_parse_error() {
        let diagnostics = normalize_source(include_str!(
            "../../tests/compose/fixtures/invalid-shape.yaml"
        ))
        .err()
        .unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].stage, DiagnosticStage::Parse);
        assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
        assert_eq!(
            diagnostics[0].message,
            "not a valid compose file — services: Invalid input: expected record, received undefined"
        );
    }

    #[test]
    fn invalid_port_returns_normalize_validation_error() {
        let diagnostics = normalize_source(include_str!(
            "../../tests/compose/fixtures/edge/invalid-port.yaml"
        ))
        .err()
        .unwrap();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].stage, DiagnosticStage::Normalize);
        assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
        assert_eq!(
            diagnostics[0].message,
            "normalized IR failed validation: compute.0.ports.0.host: Too big: expected number to be <=65535"
        );
    }

    #[test]
    fn secret_sentinels_and_healthcheck() {
        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/edge/secret-sentinels.yaml"
        ))
        .unwrap();
        assert_eq!(normalized.ir.meta.name, "secrets");
        let app = &normalized.ir.compute[0];
        assert_eq!(
            app.env
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("API_TOKEN", "TEST_ONLY_TOKEN_SENTINEL"),
                ("PASSWORD", "TEST_ONLY_PASSWORD_SENTINEL"),
            ]
        );
        assert_eq!(app.secrets, vec!["API_TOKEN", "PASSWORD"]);
        assert!(normalized.diagnostics.is_empty());

        let normalized = normalize_source(include_str!(
            "../../tests/compose/fixtures/edge/healthcheck.yaml"
        ))
        .unwrap();
        let healthcheck = normalized.ir.compute[0].healthcheck.as_ref().unwrap();
        assert_eq!(healthcheck.command, vec!["CMD", "true"]);
        assert_eq!(healthcheck.interval_seconds, 30);
        assert_eq!(healthcheck.timeout_seconds, 5);
        assert_eq!(healthcheck.retries, 3);
        assert_eq!(normalized.diagnostics.len(), 1);
        assert_eq!(
            normalized.diagnostics[0].message,
            "service \"app\": cannot parse healthcheck interval \"invalid\"; using default 30s"
        );
    }

    #[test]
    fn memory_and_duration_helpers() {
        assert_eq!(memory_to_mb("512M"), Some(512.0));
        assert_eq!(memory_to_mb("512MB"), Some(512.0));
        assert_eq!(memory_to_mb("2G"), Some(2048.0));
        assert_eq!(memory_to_mb("1024K"), Some(1.0));
        assert_eq!(memory_to_mb("banana"), None);
        assert_eq!(duration_to_seconds("30s"), Some(30.0));
        assert_eq!(duration_to_seconds("1m30s"), Some(90.0));
        assert_eq!(duration_to_seconds("500ms"), Some(1.0));
        assert_eq!(duration_to_seconds("1.5s"), Some(2.0));
        assert_eq!(duration_to_seconds("1h30m45s"), Some(5445.0));
        assert_eq!(duration_to_seconds("bad30s"), None);
        assert_eq!(duration_to_seconds("-10s"), None);
    }

    #[test]
    fn restricted_host_bindings_trim_and_stay_private() {
        let yaml = r#"
name: bindings
services:
  app:
    image: nginx:1.27
    ports:
      - " 8080:80 "
      - " 127.0.0.1:8081:81"
      - "LOCALHOST:8082:82"
      - "[::ffff:127.0.0.1]:8083:83"
      - target: 84
        published: 8084
        host_ip: " 127.0.0.1 "
      - target: 85
        published: 8085
        host_ip: " 0.0.0.0 "
"#;
        let normalized = normalize_source(yaml).unwrap();
        let ports = &normalized.ir.compute[0].ports;
        assert_eq!(ports.len(), 6);
        assert_eq!(
            (ports[0].container, ports[0].host, ports[0].public),
            (80, Some(8080), true)
        );
        for port in &ports[1..5] {
            assert!(!port.public, "expected private port {port:?}");
            assert!(port.host.is_some());
        }
        assert_eq!(
            (ports[5].container, ports[5].host, ports[5].public),
            (85, Some(8085), true)
        );
        let warnings: Vec<&str> = normalized
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(warnings[0].contains("\"127.0.0.1\""));
        assert!(warnings[1].contains("\"localhost\""));
        assert!(warnings[2].contains("[::ffff:127.0.0.1]"));
        assert!(warnings[3].contains("\"127.0.0.1\""));
    }

    #[test]
    fn build_object_defaults_context_and_accepts_args_forms() {
        let yaml = r#"
name: builds
services:
  object:
    build:
      dockerfile: Dockerfile
      args:
        FOO: bar
        DEBUG: true
  list:
    build:
      context: ./ctx
      args: ["FOO=bar", "BAZ"]
"#;
        let normalized = normalize_source(yaml).unwrap();
        assert_eq!(normalized.ir.compute[0].build_context.as_deref(), Some("."));
        assert_eq!(
            normalized.ir.compute[1].build_context.as_deref(),
            Some("./ctx")
        );
        assert!(normalized.diagnostics.is_empty());

        let diagnostics = normalize_source(
            "services:\n  app:\n    image: nginx\n    build:\n      args:\n        FOO: .inf\n",
        )
        .err()
        .unwrap();
        assert_eq!(diagnostics[0].stage, DiagnosticStage::Parse);
    }

    #[test]
    fn non_finite_and_out_of_range_numerics_are_rejected() {
        let cases = [
            (
                "services:\n  app:\n    image: nginx\n    environment: {A: .inf}\n",
                DiagnosticStage::Parse,
            ),
            (
                "services:\n  app:\n    image: nginx\n    ports: [.inf]\n",
                DiagnosticStage::Parse,
            ),
            (
                "services:\n  app:\n    image: nginx\n    ports:\n      - target: 80\n        published: .inf\n",
                DiagnosticStage::Parse,
            ),
            (
                "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          cpus: .inf\n",
                DiagnosticStage::Parse,
            ),
            (
                "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: .inf\n",
                DiagnosticStage::Parse,
            ),
            (
                "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: 9007199254740992\n",
                DiagnosticStage::Parse,
            ),
            (
                "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          cpus: \"Infinity\"\n",
                DiagnosticStage::Normalize,
            ),
            (
                "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          memory: 9007199254740992M\n",
                DiagnosticStage::Normalize,
            ),
            (
                "services:\n  app:\n    image: nginx\n    healthcheck:\n      interval: 4294967296s\n",
                DiagnosticStage::Normalize,
            ),
            (
                "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: 5000000000\n",
                DiagnosticStage::Normalize,
            ),
        ];
        for (yaml, expected_stage) in cases {
            let diagnostics = normalize_source(yaml)
                .err()
                .unwrap_or_else(|| panic!("expected failure for {yaml}"));
            assert_eq!(diagnostics[0].stage, expected_stage, "{yaml}");
        }

        let retry_error = normalize_source(
            "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: 9007199254740992\n",
        )
        .err()
        .unwrap();
        assert!(
            retry_error[0]
                .message
                .contains("Too big: expected int to be <=9007199254740991"),
            "{}",
            retry_error[0].message
        );

        let memory_error = normalize_source(
            "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          memory: 9007199254740992M\n",
        )
        .err()
        .unwrap();
        assert!(
            memory_error[0]
                .message
                .contains("compute.0.memoryMb: Too big: expected int to be <=9007199254740991"),
            "{}",
            memory_error[0].message
        );
    }

    #[test]
    fn numeric_scalars_stringify_like_javascript() {
        let yaml = r#"
name: numbers
services:
  app:
    image: nginx:1.27
    environment:
      BIG: 12345678901234567890
      SMALL: 0.0000001
      EXP: 1e21
      NEG: -0.0000001
      ZERO: -0.0
      MICRO: 0.000001
      HUGE: 1e20
"#;
        let normalized = normalize_source(yaml).unwrap();
        let env = &normalized.ir.compute[0].env;
        let values: Vec<(&str, &str)> = env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            values,
            vec![
                ("BIG", "12345678901234567000"),
                ("SMALL", "1e-7"),
                ("EXP", "1e+21"),
                ("NEG", "-1e-7"),
                ("ZERO", "0"),
                ("MICRO", "0.000001"),
                ("HUGE", "100000000000000000000"),
            ]
        );
        assert_eq!(
            f64_to_js_string(9_007_199_254_740_992.0),
            "9007199254740992"
        );
    }

    #[test]
    fn radix_js_to_number_uses_double_semantics() {
        assert_eq!(
            js_to_number("0xFFFFFFFFFFFFFFFF"),
            18_446_744_073_709_551_616.0
        );
        assert_eq!(
            f64_to_js_string(js_to_number("0xFFFFFFFFFFFFFFFF")),
            "18446744073709552000"
        );
        assert_eq!(js_to_number("0b1111"), 15.0);
        assert_eq!(js_to_number("0o777"), 511.0);
        assert!(js_to_number("0x").is_nan());
        assert!(js_to_number("0x1g").is_nan());
        assert_eq!(js_to_number(" 0x10 "), 16.0);
    }

    #[test]
    fn environment_keys_follow_js_object_order_and_null_key_is_empty() {
        let yaml = r#"
name: env-order
services:
  app:
    image: nginx:1.27
    environment:
      "2": two
      b: bee
      "10": ten
      "01": leading
      "1": one
      "4294967295": not-index
      "4294967294": index-max
"#;
        let normalized = normalize_source(yaml).unwrap();
        let keys: Vec<&str> = normalized.ir.compute[0]
            .env
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            vec!["1", "2", "10", "4294967294", "b", "01", "4294967295"]
        );

        let normalized = normalize_source(
            "services:\n  app:\n    image: nginx\n    environment: [\"2=x\", \"b=y\", \"1=z\"]\n",
        )
        .unwrap();
        let keys: Vec<&str> = normalized.ir.compute[0]
            .env
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, vec!["1", "2", "b"]);

        let normalized = normalize_source(
            "services:\n  app:\n    image: nginx\n    environment:\n      null: value\n",
        )
        .unwrap();
        let env = &normalized.ir.compute[0].env;
        assert_eq!(env.get(""), Some(&"value".to_string()));
        assert_eq!(env.len(), 1);
    }
}
