use super::*;
use crate::topology::{ParsedUrl, parse_urls};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ConnectionKind {
    Relational,
    Redis,
}

pub(super) fn connection_kind(env_name: &str) -> Option<ConnectionKind> {
    if env_name.eq_ignore_ascii_case("DATABASE_DSN") {
        Some(ConnectionKind::Relational)
    } else if env_name.eq_ignore_ascii_case("REDIS_DSN") {
        Some(ConnectionKind::Redis)
    } else {
        None
    }
}

impl ConnectionKind {
    fn accepts(self, engine: DatastoreEngine) -> bool {
        match self {
            Self::Relational => {
                matches!(engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql)
            }
            Self::Redis => engine == DatastoreEngine::Redis,
        }
    }

    fn hint_prefixes(self) -> &'static [&'static str] {
        match self {
            Self::Relational => &[
                "DB",
                "DATABASE",
                "POSTGRES",
                "POSTGRESQL",
                "PG",
                "MYSQL",
                "MARIADB",
                "SQL",
            ],
            Self::Redis => &["REDIS", "CACHE"],
        }
    }
}

pub(super) fn datastore_port(engine: DatastoreEngine) -> u16 {
    match engine {
        DatastoreEngine::Postgres => 5432,
        DatastoreEngine::Mysql => 3306,
        DatastoreEngine::Redis => 6379,
        DatastoreEngine::Mongodb | DatastoreEngine::Other => 27017,
    }
}

pub(super) fn datastore_resource(datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    match datastore.engine {
        DatastoreEngine::Postgres | DatastoreEngine::Mysql => format!("aws_db_instance.{label}"),
        DatastoreEngine::Redis => format!("aws_elasticache_replication_group.{label}"),
        DatastoreEngine::Mongodb | DatastoreEngine::Other => format!("aws_docdb_cluster.{label}"),
    }
}

pub(super) fn datastore_host(datastore: &Datastore) -> String {
    let resource = datastore_resource(datastore);
    match datastore.engine {
        DatastoreEngine::Postgres | DatastoreEngine::Mysql => format!("{resource}.address"),
        DatastoreEngine::Redis => format!("{resource}.primary_endpoint_address"),
        DatastoreEngine::Mongodb | DatastoreEngine::Other => format!("{resource}.endpoint"),
    }
}

fn scheme_matches(scheme: &str, engine: DatastoreEngine) -> bool {
    let lower = scheme.to_ascii_lowercase();
    let base = if lower == "mongodb+srv" {
        lower.as_str()
    } else {
        lower.split('+').next().unwrap_or(&lower)
    };
    match engine {
        DatastoreEngine::Postgres => matches!(base, "postgres" | "postgresql"),
        DatastoreEngine::Mysql => matches!(base, "mysql" | "mariadb" | "maria"),
        DatastoreEngine::Redis => matches!(base, "redis" | "rediss"),
        DatastoreEngine::Mongodb | DatastoreEngine::Other => {
            matches!(base, "mongo" | "mongodb" | "mongodb+srv")
        }
    }
}

pub(super) fn effective_secret_name<'a>(unit: &'a ComputeUnit, key: &'a str) -> &'a str {
    unit.env
        .get(key)
        .and_then(|value| crate::topology::secret_file_base(key, value))
        .unwrap_or(key)
}

pub(super) fn is_file_secret(unit: &ComputeUnit, key: &str) -> bool {
    unit.env
        .get(key)
        .is_some_and(|value| crate::topology::secret_file_base(key, value).is_some())
}

/// Secret keys declared by the unit, including file-based secrets present only in env.
pub(super) fn unit_secret_keys(unit: &ComputeUnit) -> Vec<&str> {
    let mut keys: Vec<&str> = Vec::new();
    for key in &unit.secrets {
        if !keys.contains(&key.as_str()) {
            keys.push(key);
        }
    }
    for key in unit.env.keys() {
        if is_file_secret(unit, key) && !keys.contains(&key.as_str()) {
            keys.push(key);
        }
    }
    keys
}

pub(super) fn secret_conflicts(unit: &ComputeUnit) -> Vec<String> {
    let mut errors = Vec::new();
    let mut seen: IndexMap<&str, &str> = IndexMap::new();
    let keys = unit_secret_keys(unit);
    for &key in &keys {
        let name = effective_secret_name(unit, key);
        if let Some(previous) = seen.get(name) {
            errors.push(format!(
                "{}: {} and {} both define environment variable {}; keep only one definition",
                quote(&unit.name),
                quote(previous),
                quote(key),
                quote(name)
            ));
        } else {
            seen.insert(name, key);
        }
        if name != key && unit.env.contains_key(name) && !keys.contains(&name) {
            errors.push(format!(
                "{}: {} and {} both define environment variable {}; keep only one definition",
                quote(&unit.name),
                quote(key),
                quote(name),
                quote(name)
            ));
        }
    }
    errors
}

#[derive(Debug)]
pub(super) struct ResolvedConnection<'a> {
    pub(super) datastore: &'a Datastore,
    pub(super) redis_index: Option<u16>,
}

pub(super) fn resolve_connection<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    key: &str,
) -> Option<Result<ResolvedConnection<'a>, String>> {
    let name = effective_secret_name(unit, key);
    let kind = connection_kind(name)?;
    let value = unit
        .env
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());

    if let Some(value) = value
        && !is_file_secret(unit, key)
    {
        let urls = parse_urls(value);
        if urls.len() != 1 || !value.contains("://") {
            return Some(Err(
                "the original connection value is not a single connection URL".to_string(),
            ));
        }
        let url = &urls[0];
        // Reject prefixes and suffixes that the generic parser would otherwise ignore.
        let start = offset(value, url.scheme);
        if start != 0 || value.chars().any(char::is_whitespace) {
            return Some(Err(
                "the original connection value is not a single connection URL".to_string(),
            ));
        }
        let Some(datastore) = ir
            .datastores
            .iter()
            .find(|datastore| datastore.name == url.host)
        else {
            return Some(Err(
                "the original connection URL does not point to a managed datastore in this project"
                    .to_string(),
            ));
        };
        if !kind.accepts(datastore.engine) || !scheme_matches(url.scheme, datastore.engine) {
            return Some(Err(format!(
                "the connection protocol does not match datastore {}",
                quote(&datastore.name)
            )));
        }
        if let Some((_, query)) = value.split_once('?')
            && query.split('&').any(|part| {
                let param = part.split('=').next().unwrap_or(part);
                matches!(param, "host" | "hostaddr" | "port" | "dbname")
            })
        {
            return Some(Err(
                "the original connection URL overrides its target in query parameters".to_string(),
            ));
        }
        let mut redis_index = None;
        if kind == ConnectionKind::Redis {
            let path = url.path.trim_matches('/');
            if !path.is_empty() {
                match path.parse::<u16>() {
                    Ok(index) if index <= 15 => redis_index = Some(index),
                    _ => {
                        return Some(Err(
                            "the Redis URL specifies an unsupported database index".to_string()
                        ));
                    }
                }
            }
        } else if let Some(database) = url.database {
            let identity = database_identity(ir, datastore);
            let expected = identity.database.as_deref().unwrap_or(
                if datastore.engine == DatastoreEngine::Postgres {
                    "postgres"
                } else {
                    "mysql"
                },
            );
            if database != expected {
                return Some(Err(format!(
                    "the original connection URL selects a different database on {}",
                    quote(&datastore.name)
                )));
            }
        }
        return Some(Ok(ResolvedConnection {
            datastore,
            redis_index,
        }));
    }

    let candidates: Vec<&Datastore> = ir
        .datastores
        .iter()
        .filter(|datastore| kind.accepts(datastore.engine))
        .collect();

    let mut hints: Vec<&str> = Vec::new();
    for (env_key, env_value) in &unit.env {
        if unit.secrets.contains(env_key) {
            continue;
        }
        if let Some(prefix) = host_prefix(env_key)
            && kind.hint_prefixes().contains(&prefix.as_str())
        {
            let host = env_value.trim();
            if !hints.contains(&host) {
                hints.push(host);
            }
        }
    }
    if !hints.is_empty() {
        if hints.len() > 1 {
            return Some(Err(
                "the service defines multiple host variables for this connection".to_string(),
            ));
        }
        return Some(
            candidates
                .iter()
                .find(|datastore| datastore.name == hints[0])
                .map(|datastore| ResolvedConnection {
                    datastore,
                    redis_index: None,
                })
                .ok_or_else(|| {
                    "the service host variable does not point to a compatible managed datastore"
                        .to_string()
                }),
        );
    }

    let dependencies: Vec<&Datastore> = candidates
        .iter()
        .copied()
        .filter(|datastore| unit.depends_on.contains(&datastore.name))
        .collect();
    let selected = match dependencies.as_slice() {
        [only] => Ok(*only),
        [] => match candidates.as_slice() {
            [only] => Ok(*only),
            [] => Err("no compatible managed datastore is declared".to_string()),
            _ => Err(
                "multiple compatible datastores exist and the service does not identify one"
                    .to_string(),
            ),
        },
        _ => Err("the service depends on multiple compatible datastores".to_string()),
    };
    Some(selected.map(|datastore| ResolvedConnection {
        datastore,
        redis_index: None,
    }))
}

pub(super) fn host_prefix(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    if upper == "HOST" || upper == "HOSTNAME" {
        return Some(String::new());
    }
    if upper == "PGHOST" {
        return Some("PG".to_string());
    }
    upper
        .strip_suffix("_HOSTNAME")
        .or_else(|| upper.strip_suffix("_HOST"))
        .map(str::to_string)
}

fn port_prefix(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    if upper == "PGPORT" {
        return Some("PG".to_string());
    }
    if upper == "PORT" {
        return Some(String::new());
    }
    upper.strip_suffix("_PORT").map(str::to_string)
}

pub(super) fn discovery_service_name(name: &str) -> String {
    tf_name(name)
}

pub(super) fn discovery_namespace() -> &'static str {
    "${local.dodeploy_project}.local"
}

fn offset(base: &str, part: &str) -> usize {
    (part.as_ptr() as usize).saturating_sub(base.as_ptr() as usize)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Literal(String),
    Expr(String),
}

/// An environment value containing literal text and trusted Terraform expressions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct EnvValue {
    parts: Vec<Part>,
}

impl EnvValue {
    fn literal(value: &str) -> Self {
        let mut out = Self::default();
        out.push_literal(value);
        out
    }

    fn push_literal(&mut self, value: &str) {
        if !value.is_empty() {
            self.parts.push(Part::Literal(value.to_string()));
        }
    }

    fn push_expr(&mut self, value: &str) {
        self.parts.push(Part::Expr(value.to_string()));
    }

    pub(super) fn hcl(&self) -> String {
        let mut out = String::from("\"");
        for part in &self.parts {
            match part {
                Part::Literal(value) => out.push_str(&escape_template_literal(value)),
                Part::Expr(value) => out.push_str(&format!("${{{value}}}")),
            }
        }
        out.push('"');
        out
    }

    pub(super) fn shell(&self, key: &str) -> String {
        let out = format!("{key}=");
        // Terraform evaluates expressions before the shell starts. Generated expressions
        // resolve only to DNS names or ports.
        let mut shell = String::from("'");
        shell.push_str(&escape_template_markers(&out).replace('\'', "'\\''"));
        for part in &self.parts {
            match part {
                Part::Literal(value) => {
                    shell.push_str(&escape_template_markers(value).replace('\'', "'\\''"));
                }
                Part::Expr(value) => shell.push_str(&format!("${{{value}}}")),
            }
        }
        shell.push('\'');
        shell
    }
}

fn host_target<'a>(ir: &'a ProjectIR, unit: &ComputeUnit, value: &str) -> Option<Target<'a>> {
    if value == unit.name {
        return None;
    }
    if let Some(datastore) = ir.datastores.iter().find(|item| item.name == value) {
        return Some(Target::Datastore(datastore));
    }
    ir.compute
        .iter()
        .find(|item| item.name == value)
        .map(Target::Compute)
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Datastore(&'a Datastore),
    Compute(&'a ComputeUnit),
}

fn paired_host<'a>(unit: &'a ComputeUnit, prefix: &str) -> Option<&'a str> {
    unit.env.iter().find_map(|(key, value)| {
        if !unit.secrets.contains(key) && host_prefix(key).as_deref() == Some(prefix) {
            Some(value.as_str())
        } else {
            None
        }
    })
}

fn standalone_port_target<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    prefix: &str,
) -> Option<&'a Datastore> {
    let kind = if ConnectionKind::Relational.hint_prefixes().contains(&prefix) {
        ConnectionKind::Relational
    } else if ConnectionKind::Redis.hint_prefixes().contains(&prefix) {
        ConnectionKind::Redis
    } else {
        return ir
            .datastores
            .iter()
            .find(|datastore| datastore.name.to_ascii_uppercase().replace('-', "_") == prefix);
    };
    let candidates: Vec<&Datastore> = ir
        .datastores
        .iter()
        .filter(|datastore| kind.accepts(datastore.engine))
        .filter(|datastore| match prefix {
            "POSTGRES" | "POSTGRESQL" | "PG" => datastore.engine == DatastoreEngine::Postgres,
            "MYSQL" | "MARIADB" => datastore.engine == DatastoreEngine::Mysql,
            _ => true,
        })
        .collect();
    let dependent: Vec<&Datastore> = candidates
        .iter()
        .copied()
        .filter(|datastore| unit.depends_on.contains(&datastore.name))
        .collect();
    match (dependent.as_slice(), candidates.as_slice()) {
        ([only], _) => Some(*only),
        ([], [only]) => Some(*only),
        _ => None,
    }
}

fn url_host_range(value: &str, url: &ParsedUrl<'_>) -> Option<(usize, usize)> {
    if url.host.is_empty() {
        return None;
    }
    let start = offset(value, url.host);
    let end = start + url.host.len();
    (value.get(start..end) == Some(url.host)).then_some((start, end))
}

pub(super) fn translate_env(
    ir: &ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    value: &str,
) -> EnvValue {
    if host_prefix(key).is_some() {
        match host_target(ir, unit, value) {
            Some(Target::Datastore(datastore)) => {
                let mut out = EnvValue::default();
                out.push_expr(&datastore_host(datastore));
                return out;
            }
            Some(Target::Compute(target)) if ir.network.service_discovery => {
                let mut out = EnvValue::default();
                out.push_literal(&format!("{}.", discovery_service_name(&target.name)));
                out.push_expr("local.dodeploy_project");
                out.push_literal(".local");
                return out;
            }
            _ => {}
        }
    }

    if let Some(prefix) = port_prefix(key) {
        if let Some(host) = paired_host(unit, &prefix) {
            match host_target(ir, unit, host) {
                Some(Target::Datastore(datastore)) => {
                    return EnvValue::literal(&datastore_port(datastore.engine).to_string());
                }
                Some(Target::Compute(target)) => {
                    if let Ok(port) = value.parse::<u16>()
                        && !target.ports.iter().any(|item| item.container == port)
                    {
                        let mapped: Vec<u16> = target
                            .ports
                            .iter()
                            .filter(|item| item.host == Some(port))
                            .map(|item| item.container)
                            .collect();
                        if let [only] = mapped.as_slice() {
                            return EnvValue::literal(&only.to_string());
                        }
                    }
                }
                None => {}
            }
        } else if !prefix.is_empty()
            && let Some(datastore) = standalone_port_target(ir, unit, &prefix)
        {
            return EnvValue::literal(&datastore_port(datastore.engine).to_string());
        }
    }

    let mut out = EnvValue::default();
    let mut cursor = 0;
    for url in parse_urls(value) {
        if url.host == unit.name {
            continue;
        }
        let Some((start, end)) = url_host_range(value, &url) else {
            continue;
        };
        if start < cursor {
            continue;
        }
        if let Some(target) = ir.compute.iter().find(|item| item.name == url.host) {
            if ir.network.service_discovery {
                out.push_literal(&value[cursor..start]);
                out.push_literal(&format!("{}.", discovery_service_name(&target.name)));
                out.push_expr("local.dodeploy_project");
                out.push_literal(".local");
                cursor = end;
            }
        } else if let Some(datastore) = ir
            .datastores
            .iter()
            .find(|item| item.name == url.host && scheme_matches(url.scheme, item.engine))
        {
            out.push_literal(&value[cursor..start]);
            out.push_expr(&datastore_host(datastore));
            cursor = end;
            if url.port.is_some()
                && let Some(after) = value[end..].strip_prefix(':')
            {
                let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 {
                    out.push_literal(&format!(":{}", datastore_port(datastore.engine)));
                    cursor = end + 1 + digits;
                }
            }
        }
    }
    out.push_literal(&value[cursor..]);
    out
}

fn default_url_port(scheme: &str) -> Option<u16> {
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    }
}

/// Datastores and services referenced by a compute unit, with the ports needed to reach them.
pub(super) fn referenced_connections(ir: &ProjectIR, unit: &ComputeUnit) -> Vec<(String, u16)> {
    let mut refs: Vec<(String, u16)> = Vec::new();
    let mut add = |name: &str, port: u16| {
        if name != unit.name
            && !refs
                .iter()
                .any(|(existing, existing_port)| existing == name && *existing_port == port)
        {
            refs.push((name.to_string(), port));
        }
    };

    let mut add_target = |name: &str, port: Option<u16>| {
        if let Some(datastore) = ir.datastores.iter().find(|item| item.name == name) {
            add(&datastore.name, datastore_port(datastore.engine));
        } else if let Some(target) = ir.compute.iter().find(|item| item.name == name) {
            if let Some(port) = port {
                add(&target.name, port);
            } else {
                for item in &target.ports {
                    add(&target.name, item.container);
                }
            }
        }
    };

    for dependency in &unit.depends_on {
        add_target(dependency, None);
    }
    for (key, value) in &unit.env {
        if host_prefix(key).is_some() {
            let prefix = host_prefix(key).unwrap_or_default();
            let paired_port = unit.env.iter().find_map(|(other, port)| {
                if port_prefix(other).as_deref() == Some(prefix.as_str())
                    && !unit.secrets.contains(other)
                {
                    match translate_env(ir, unit, other, port).parts.as_slice() {
                        [Part::Literal(literal)] => literal.parse::<u16>().ok(),
                        _ => None,
                    }
                } else {
                    None
                }
            });
            add_target(value, paired_port);
        } else if !unit.secrets.contains(key)
            && let Some(prefix) = port_prefix(key)
            && !prefix.is_empty()
            && paired_host(unit, &prefix).is_none()
            && let Some(datastore) = standalone_port_target(ir, unit, &prefix)
        {
            add_target(&datastore.name, None);
        }

        for url in parse_urls(value) {
            if ir
                .datastores
                .iter()
                .any(|datastore| datastore.name == url.host)
            {
                add_target(url.host, None);
            } else if let Some(target) = ir.compute.iter().find(|item| item.name == url.host) {
                let port = url.port.or_else(|| {
                    if target.ports.is_empty() {
                        default_url_port(url.scheme)
                    } else {
                        None
                    }
                });
                add_target(url.host, port);
            }
        }
    }
    for key in unit_secret_keys(unit) {
        if let Some(Ok(resolved)) = resolve_connection(ir, unit, key) {
            add_target(&resolved.datastore.name, None);
        }
    }
    refs
}

pub(super) fn remaining_reference_warnings(ir: &ProjectIR) -> Vec<Diagnostic> {
    let mut warnings = Vec::new();
    for unit in &ir.compute {
        for (key, value) in &unit.env {
            if unit.secrets.contains(key) || is_file_secret(unit, key) {
                continue;
            }
            let translated = translate_env(ir, unit, key, value);
            let mut remaining = String::new();
            for part in &translated.parts {
                match part {
                    Part::Literal(text) => remaining.push_str(text),
                    Part::Expr(_) => remaining.push('\0'),
                }
            }
            // Discovery addresses are rendered as "<service>." followed by an expression.
            let mut tokens: Vec<&str> = Vec::new();
            for token in remaining
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')))
            {
                if !token.is_empty() {
                    tokens.push(token);
                }
            }
            let mut reported: Vec<&str> = Vec::new();
            for name in ir
                .compute
                .iter()
                .map(|item| item.name.as_str())
                .chain(ir.datastores.iter().map(|item| item.name.as_str()))
            {
                if name == unit.name || reported.contains(&name) {
                    continue;
                }
                let found = tokens.iter().any(|token| {
                    *token == name || token.split_once(':').is_some_and(|(host, _)| host == name)
                });
                if found {
                    reported.push(name);
                    warnings.push(Diagnostic::warning(
                        DiagnosticStage::Render,
                        format!(
                            "{}: environment variable {} still refers to Compose service {}; verify or replace this reference before applying",
                            quote(&unit.name),
                            quote(key),
                            quote(name)
                        ),
                    ));
                }
            }
        }
    }
    warnings
}
