use serde_json::Value;

const META: &[&str] = &["name", "region", "source", "provider", "budget"];
const PORT: &[&str] = &["container", "host", "protocol", "public"];
const HEALTH: &[&str] = &["command", "intervalSeconds", "timeoutSeconds", "retries"];
const SECRET_MOUNT: &[&str] = &["source", "target"];
const COMPUTE: &[&str] = &[
    "name",
    "source",
    "kind",
    "target",
    "image",
    "buildContext",
    "ports",
    "cpu",
    "memoryMb",
    "env",
    "secrets",
    "command",
    "entrypoint",
    "healthcheck",
    "dependsOn",
    "secretMounts",
];
const DATASTORE: &[&str] = &["name", "engine", "version", "detected"];
const STORAGE: &[&str] = &["name", "kind", "source", "sharedBy", "sizeGb"];
const RULE: &[&str] = &["from", "to", "port"];
const NETWORK: &[&str] = &[
    "vpcCidr",
    "availabilityZones",
    "publicIngress",
    "loadBalancer",
    "serviceDiscovery",
    "securityGroupRules",
];
const CONTRACT: &[&str] = &["name", "username", "database"];
const PROJECT: &[&str] = &[
    "meta",
    "compute",
    "datastores",
    "storage",
    "network",
    "datastoreContracts",
    "externalServices",
];

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            current.push(
                (previous[j + 1] + 1)
                    .min(current[j] + 1)
                    .min(previous[j] + usize::from(ca != cb)),
            );
        }
        previous = current;
    }
    previous[b.len()]
}

pub(crate) fn suggestion<'a>(
    unknown: &str,
    allowed: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    allowed
        .into_iter()
        .map(|candidate| (distance(unknown, candidate), candidate))
        .filter(|(d, candidate)| *d <= 2.max(candidate.len() / 3))
        .min_by_key(|(d, _)| *d)
        .map(|(_, candidate)| candidate)
}

fn object(value: &Value, path: &str, allowed: &[&str], errors: &mut Vec<String>) {
    if let Some(map) = value.as_object() {
        for key in map.keys() {
            if !allowed.contains(&key.as_str()) {
                let field = join(path, key);
                let hint = match suggestion(key, allowed.iter().copied()) {
                    Some(candidate) => format!("; did you mean \"{candidate}\"?"),
                    None => format!("; allowed fields: {}", allowed.join(", ")),
                };
                errors.push(format!("{field}: unknown field{hint}"));
            }
        }
    }
}

fn array(value: &Value, path: &str, mut visit: impl FnMut(&Value, &str)) {
    if let Some(items) = value.as_array() {
        for (index, item) in items.iter().enumerate() {
            visit(item, &join(path, &index.to_string()));
        }
    }
}

pub(crate) fn unknown_fields(value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    object(value, "", PROJECT, &mut errors);
    if let Some(meta) = value.get("meta") {
        object(meta, "meta", META, &mut errors);
    }
    if let Some(compute) = value.get("compute") {
        array(compute, "compute", |unit, path| {
            object(unit, path, COMPUTE, &mut errors);
            for (field, allowed) in [("ports", PORT), ("secretMounts", SECRET_MOUNT)] {
                if let Some(items) = unit.get(field) {
                    array(items, &join(path, field), |item, item_path| {
                        object(item, item_path, allowed, &mut errors);
                    });
                }
            }
            if let Some(health) = unit.get("healthcheck") {
                object(health, &join(path, "healthcheck"), HEALTH, &mut errors);
            }
        });
    }
    for (field, allowed) in [
        ("datastores", DATASTORE),
        ("storage", STORAGE),
        ("datastoreContracts", CONTRACT),
    ] {
        if let Some(items) = value.get(field) {
            array(items, field, |item, path| {
                object(item, path, allowed, &mut errors);
            });
        }
    }
    if let Some(network) = value.get("network") {
        object(network, "network", NETWORK, &mut errors);
        if let Some(rules) = network.get("securityGroupRules") {
            array(rules, "network.securityGroupRules", |rule, path| {
                object(rule, path, RULE, &mut errors);
            });
        }
    }
    errors
}

fn closed_schema(fields: &[(&str, Value)]) -> Value {
    let properties: serde_json::Map<String, Value> = fields
        .iter()
        .map(|(name, schema)| (name.to_string(), schema.clone()))
        .collect();
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    })
}

fn simple_schema(fields: &[&str]) -> Value {
    let properties: serde_json::Map<String, Value> = fields
        .iter()
        .map(|name| (name.to_string(), serde_json::json!({})))
        .collect();
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    })
}

pub(crate) fn project_schema() -> Value {
    use serde_json::json;
    let list = |items: Value| json!({"type": "array", "items": items});
    let mut compute = simple_schema(COMPUTE);
    compute["properties"]["ports"] = list(simple_schema(PORT));
    let mut health = simple_schema(HEALTH);
    health["type"] = json!(["object", "null"]);
    compute["properties"]["healthcheck"] = health;
    compute["properties"]["secretMounts"] = list(simple_schema(SECRET_MOUNT));
    compute["properties"]["env"] = json!({
        "type": "object",
        "additionalProperties": {"type": "string"},
    });
    let mut network = simple_schema(NETWORK);
    network["properties"]["securityGroupRules"] = list(simple_schema(RULE));
    let mut project = closed_schema(&[
        ("meta", simple_schema(META)),
        ("compute", list(compute)),
        ("datastores", list(simple_schema(DATASTORE))),
        ("storage", list(simple_schema(STORAGE))),
        ("network", network),
        ("datastoreContracts", list(simple_schema(CONTRACT))),
        (
            "externalServices",
            list(json!({"type": "string", "minLength": 1})),
        ),
    ]);
    project["description"] = json!("ProjectIR JSON object");
    project
}
