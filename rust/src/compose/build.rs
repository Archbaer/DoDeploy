use super::*;

pub(super) fn validate_ir(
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

pub(super) fn push_integer_issue(value: f64, path: &[String], issues: &mut Vec<Issue>) -> bool {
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

pub(super) fn push_safe_integer_issue(
    value: f64,
    path: &[String],
    issues: &mut Vec<Issue>,
) -> bool {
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

pub(super) fn validate_port_number(value: f64, path: &[String], issues: &mut Vec<Issue>) {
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

pub(super) fn validate_duration_field(value: f64, path: &[String], issues: &mut Vec<Issue>) {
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

pub(super) fn validate_retries_field(value: f64, path: &[String], issues: &mut Vec<Issue>) {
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

pub(super) fn engine_port(engine: DatastoreEngine) -> Option<f64> {
    match engine {
        DatastoreEngine::Postgres => Some(5432.0),
        DatastoreEngine::Mysql => Some(3306.0),
        DatastoreEngine::Redis => Some(6379.0),
        DatastoreEngine::Mongodb => Some(27017.0),
        DatastoreEngine::Other => None,
    }
}

pub(super) fn raw_security_rules(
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

pub(super) fn build_ir(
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
            execution: unit.execution,
            secret_mounts: unit.secret_mounts,
        })
        .collect();
    let mut datastore_contracts = Vec::new();
    let datastores: Vec<Datastore> = datastores
        .into_iter()
        .map(|datastore| {
            if datastore.username.is_some() || datastore.database.is_some() {
                datastore_contracts.push(DatastoreContract {
                    name: datastore.name.clone(),
                    username: datastore.username,
                    database: datastore.database,
                });
            }
            Datastore {
                name: datastore.name,
                engine: datastore.engine,
                version: datastore.version,
                detected: true,
            }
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
        datastore_contracts,
        external_services: Vec::new(),
    }
}
