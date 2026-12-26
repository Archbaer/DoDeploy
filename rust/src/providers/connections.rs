use indexmap::{IndexMap, IndexSet};

use crate::hcl::quote;
use crate::ir::{ComputeUnit, Datastore, DatastoreEngine, ProjectIR};
use crate::topology::{ParsedUrl, parse_urls};

/// Identify the datastore engine named by a connection URL scheme.
pub(crate) fn scheme_engine(scheme: &str) -> Option<DatastoreEngine> {
    match scheme.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => Some(DatastoreEngine::Postgres),
        "mysql" | "mariadb" | "maria" => Some(DatastoreEngine::Mysql),
        "redis" | "rediss" => Some(DatastoreEngine::Redis),
        "mongo" | "mongodb" | "mongodb+srv" => Some(DatastoreEngine::Mongodb),
        _ => None,
    }
}

/// Parse a connection value only when the entire value is one URL.
pub(crate) fn single_url(value: &str) -> Option<ParsedUrl<'_>> {
    let value = value.trim();
    let spans = crate::topology::url_spans(value);
    if spans.as_slice() != [(0, value.len())] {
        return None;
    }
    let mut urls = parse_urls(value);
    if urls.len() == 1 { urls.pop() } else { None }
}

/// Return the path, query, and fragment following a URL's authority.
pub(crate) fn url_suffix(raw: &str) -> &str {
    let Some(scheme_end) = raw.find("://") else {
        return "";
    };
    let rest = &raw[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &rest[authority_end..]
}

pub(crate) fn decode_parameter(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                char::from(bytes[index + 1]).to_digit(16),
                char::from(bytes[index + 2]).to_digit(16),
            )
        {
            out.push((high * 16 + low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).to_ascii_lowercase()
}

/// Query parameters must not silently redirect a generated connection.
pub(crate) fn overrides_connection_target(value: &str) -> bool {
    let suffix = url_suffix(value);
    suffix.split_once('?').is_some_and(|(_, query)| {
        query.split(['&', ';', '#']).any(|pair| {
            let name = decode_parameter(pair.split('=').next().unwrap_or(""));
            matches!(
                name.as_str(),
                "host" | "hostaddr" | "dbname" | "database" | "port"
            )
        })
    })
}

pub(crate) fn numeric_redis_index(path: &str) -> Option<u16> {
    if path.is_empty() || !path.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    path.parse().ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Selection<'a> {
    None,
    One(&'a Datastore),
    Multiple,
}

/// Select a datastore only when the candidates identify exactly one.
pub(crate) fn unique_datastore<'a>(
    candidates: impl IntoIterator<Item = &'a Datastore>,
) -> Selection<'a> {
    let mut selected: Option<&Datastore> = None;
    for candidate in candidates {
        match selected {
            None => selected = Some(candidate),
            Some(previous) if previous.name == candidate.name => {}
            Some(_) => return Selection::Multiple,
        }
    }
    selected.map_or(Selection::None, Selection::One)
}

pub(crate) fn dependent_datastores<'a>(
    ir: &'a ProjectIR,
    unit: &ComputeUnit,
    accepts: impl Fn(&Datastore) -> bool,
) -> Vec<&'a Datastore> {
    ir.datastores
        .iter()
        .filter(|datastore| unit.depends_on.contains(&datastore.name) && accepts(datastore))
        .collect()
}

/// Return the original-case prefix of a conventional host variable.
pub(crate) fn host_prefix(key: &str) -> Option<&str> {
    let upper = key.to_ascii_uppercase();
    if upper == "HOST" || upper == "HOSTNAME" {
        return Some("");
    }
    if upper == "PGHOST" {
        return Some(&key[..2]);
    }
    for suffix in ["_HOSTNAME", "_HOST"] {
        if upper.ends_with(suffix) {
            return Some(&key[..key.len() - suffix.len()]);
        }
    }
    None
}

/// Return the original-case prefix of a conventional port variable.
pub(crate) fn port_prefix(key: &str) -> Option<&str> {
    let upper = key.to_ascii_uppercase();
    if upper == "PORT" {
        return Some("");
    }
    if upper == "PGPORT" {
        return Some(&key[..2]);
    }
    upper
        .ends_with("_PORT")
        .then(|| &key[..key.len() - "_PORT".len()])
}

pub(crate) fn effective_secret_name<'a>(unit: &'a ComputeUnit, key: &'a str) -> &'a str {
    unit.env
        .get(key)
        .and_then(|value| crate::topology::secret_file_base(key, value))
        .unwrap_or(key)
}

pub(crate) fn is_file_secret(unit: &ComputeUnit, key: &str) -> bool {
    unit.env
        .get(key)
        .is_some_and(|value| crate::topology::secret_file_base(key, value).is_some())
}

/// Secret keys declared by the unit, including file-based secrets present only in env.
pub(crate) fn unit_secret_keys(unit: &ComputeUnit) -> Vec<&str> {
    let mut keys: IndexSet<&str> = unit.secrets.iter().map(String::as_str).collect();
    for key in unit.env.keys() {
        if is_file_secret(unit, key) {
            keys.insert(key);
        }
    }
    keys.into_iter().collect()
}

/// Find secrets that would produce the same environment variable after translation.
pub(crate) fn secret_conflicts(unit: &ComputeUnit) -> Vec<String> {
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

/// Allocate a distinct Terraform variable for each secret.
pub(crate) fn allocate_variable(base: &str, used: &mut IndexSet<String>) -> String {
    let mut candidate = base.to_string();
    let mut suffix = 2;
    while !used.insert(candidate.clone()) {
        candidate = format!("{base}_{suffix}");
        suffix += 1;
    }
    candidate
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Family {
    Relational,
    Redis,
    Mongo,
}

pub(crate) fn engine_family(engine: DatastoreEngine) -> Family {
    match engine {
        DatastoreEngine::Postgres | DatastoreEngine::Mysql => Family::Relational,
        DatastoreEngine::Redis => Family::Redis,
        DatastoreEngine::Mongodb | DatastoreEngine::Other => Family::Mongo,
    }
}

/// Classify a variable prefix such as DB, PAYMENTS_DB, or REDIS.
pub(crate) fn prefix_family(prefix: &str) -> Option<Family> {
    let upper = prefix.to_ascii_uppercase();
    if matches!(upper.as_str(), "PG" | "PGSQL") {
        return Some(Family::Relational);
    }
    for token in upper.split(['_', '-']).rev() {
        match token {
            "DB" | "DATABASE" | "POSTGRES" | "POSTGRESQL" | "PG" | "MYSQL" | "MARIADB" | "SQL" => {
                return Some(Family::Relational);
            }
            "REDIS" | "CACHE" | "VALKEY" => return Some(Family::Redis),
            "MONGO" | "MONGODB" | "DOCUMENTDB" => return Some(Family::Mongo),
            _ => {}
        }
    }
    None
}

/// Prefix of a connection URL variable, such as ORDERS_DATABASE for ORDERS_DATABASE_URL.
pub(crate) fn connection_prefix(key: &str) -> Option<&str> {
    let upper = key.to_ascii_uppercase();
    if upper == "DSN" {
        return Some("");
    }
    for suffix in ["_CONNECTION_STRING", "_DSN", "_URL", "_URI", "_ENDPOINT"] {
        if upper.ends_with(suffix) && key.len() > suffix.len() {
            return Some(&key[..key.len() - suffix.len()]);
        }
    }
    None
}

pub(crate) fn url_family(scheme: &str) -> Option<Family> {
    let lower = scheme.to_ascii_lowercase();
    let base = if lower == "mongodb+srv" {
        lower.as_str()
    } else {
        lower.split('+').next().unwrap_or(&lower)
    };
    scheme_engine(base).map(engine_family)
}

fn normalized_name(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch == '-' || ch == '.' {
                '_'
            } else {
                ch.to_ascii_lowercase()
            }
        })
        .collect()
}

/// Whether the service names an external endpoint of the given datastore family.
pub(crate) fn names_external_datastore(ir: &ProjectIR, unit: &ComputeUnit, family: Family) -> bool {
    let managed = |host: &str| {
        ir.datastores
            .iter()
            .any(|d| d.name == host && engine_family(d.engine) == family)
    };
    for (key, value) in &unit.env {
        if is_file_secret(unit, key) {
            continue;
        }
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        for url in parse_urls(value) {
            if url_family(url.scheme) == Some(family) && !managed(url.host) {
                return true;
            }
        }
        let prefix = host_prefix(key).or_else(|| address_prefix(key));
        if let Some(prefix) = prefix
            && prefix_family(prefix) == Some(family)
            && !value.contains("://")
        {
            let host = match value.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') && port.parse::<u16>().is_ok() => host,
                _ => value,
            };
            if !managed(host) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn address_prefix(key: &str) -> Option<&str> {
    let upper = key.to_ascii_uppercase();
    for suffix in ["_ADDRESS", "_ADDR", "_SERVER", "_ENDPOINT"] {
        if upper.ends_with(suffix) && key.len() > suffix.len() {
            return Some(&key[..key.len() - suffix.len()]);
        }
    }
    None
}

/// Check whether a file secret identifies the datastore selected for it.
/// Returns a datastore named directly by the secret filename when there is one.
pub(crate) fn file_connection_target<'a>(
    ir: &'a ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    family: Family,
) -> Result<Option<&'a Datastore>, String> {
    if !is_file_secret(unit, key) {
        return Ok(None);
    }
    if names_external_datastore(ir, unit, family) {
        return Err(
            "the service also names an external or incompatible datastore for this file secret"
                .to_string(),
        );
    }
    let path = unit.env[key].trim();
    let rest = path.strip_prefix("/run/secrets/").unwrap_or("");
    if rest.is_empty() || rest.contains('/') || rest == "." || rest == ".." {
        return Err("the secret filename does not identify a managed datastore".to_string());
    }
    let filename = normalized_name(rest);
    let base = normalized_name(effective_secret_name(unit, key));

    let mut exact = Vec::new();
    for datastore in &ir.datastores {
        if normalized_name(&datastore.name) == filename {
            exact.push(datastore);
        }
    }
    if exact.is_empty() {
        for datastore in &ir.datastores {
            let name = normalized_name(&datastore.name);
            if ["_dsn", "_url", "_uri", "_connection", "_connection_string"]
                .iter()
                .any(|suffix| filename == format!("{name}{suffix}"))
            {
                exact.push(datastore);
            }
        }
    }
    match exact.as_slice() {
        [datastore] if engine_family(datastore.engine) == family => {
            return Ok(Some(*datastore));
        }
        [_] => {
            return Err("the secret filename identifies an incompatible datastore".to_string());
        }
        [] => {}
        _ => return Err("the secret filename identifies multiple datastores".to_string()),
    }

    let generic: &[&str] = match family {
        Family::Relational => &[
            "database",
            "database_dsn",
            "database_url",
            "database_uri",
            "database_connection",
            "database_connection_string",
            "db",
            "db_dsn",
            "db_url",
            "db_uri",
            "db_connection",
            "db_connection_string",
            "postgres",
            "postgres_dsn",
            "postgres_url",
            "postgresql",
            "postgresql_url",
            "mysql",
            "mysql_dsn",
            "mysql_url",
        ],
        Family::Redis => &[
            "redis",
            "redis_dsn",
            "redis_url",
            "redis_uri",
            "redis_connection",
            "redis_connection_string",
            "cache",
            "cache_dsn",
            "cache_url",
        ],
        Family::Mongo => &["mongodb", "mongodb_url", "mongodb_uri", "mongo_url"],
    };
    if filename == base || generic.contains(&filename.as_str()) {
        return Ok(None);
    }
    // An explicit host variable identifies the target without relying on a fallback.
    let explicit_host = unit.env.iter().any(|(name, value)| {
        !unit.secrets.contains(name)
            && host_prefix(name).is_some_and(|prefix| {
                let prefix = prefix.to_ascii_uppercase();
                let generic_prefix = match family {
                    Family::Relational => matches!(
                        prefix.as_str(),
                        "DB" | "DATABASE" | "POSTGRES" | "POSTGRESQL" | "PG" | "MYSQL" | "MARIADB"
                    ),
                    Family::Redis => matches!(prefix.as_str(), "REDIS" | "CACHE"),
                    Family::Mongo => matches!(prefix.as_str(), "MONGO" | "MONGODB"),
                };
                generic_prefix
                    && ir
                        .datastores
                        .iter()
                        .any(|d| d.name == value.trim() && engine_family(d.engine) == family)
            })
    });
    if explicit_host && !filename.starts_with("external") {
        return Ok(None);
    }
    Err("the secret filename does not identify a managed datastore".to_string())
}

/// Parse a bare `host:port` value, excluding URLs and unbracketed IPv6 addresses.
pub(crate) fn bare_host_port(value: &str) -> Option<(&str, u16)> {
    let value = value.trim();
    if value.contains("://") {
        return None;
    }
    let (host, port) = value.rsplit_once(':')?;
    if host.is_empty()
        || host.contains(':')
        || port.is_empty()
        || !port.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|p| *p > 0)?;
    Some((host, port))
}

/// Extract a host from a conventional host variable or a bare host:port value.
pub(crate) fn network_reference<'a>(key: &str, value: &'a str) -> Option<(&'a str, Option<u16>)> {
    if let Some((host, port)) = bare_host_port(value) {
        return Some((host, Some(port)));
    }
    if host_prefix(key).is_some() && !value.contains("://") {
        return Some((value.trim(), None));
    }
    None
}

pub(crate) fn is_loopback(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    let lower = lower
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&lower);
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "::1"
        || lower
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Variables whose values describe identities or labels rather than network endpoints.
pub(crate) fn is_non_network_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "PGUSER" | "PGDATABASE" | "USER" | "USERNAME" | "NAME" | "DATABASE"
    ) {
        return true;
    }
    [
        "_USER",
        "_USERNAME",
        "_NAME",
        "_DATABASE",
        "_DB",
        "_SCHEMA",
        "_PASSWORD",
        "_LABEL",
        "_TITLE",
        "_DESCRIPTION",
        "_QUEUE",
        "_TOPIC",
        "_BUCKET",
    ]
    .iter()
    .any(|suffix| upper.ends_with(suffix))
}

/// Conventional names for automatically synthesized database and Redis connections.
pub(crate) fn alias_family(key: &str) -> Option<Family> {
    let upper = key.to_ascii_uppercase();
    if upper == "DATABASE_DSN" || upper == "DB_DSN" {
        return Some(Family::Relational);
    }
    if upper == "REDIS_DSN" {
        return Some(Family::Redis);
    }
    for (suffix, family) in [
        ("DATABASE_URL", Family::Relational),
        ("DATABASE_URI", Family::Relational),
        ("REDIS_URL", Family::Redis),
        ("REDIS_URI", Family::Redis),
    ] {
        if upper == suffix
            || upper
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('_') && prefix.len() > 1)
        {
            return Some(family);
        }
    }
    if matches!(upper.as_str(), "DB_URL" | "DB_URI") {
        return Some(Family::Relational);
    }
    None
}

/// Resolve a prefixed connection variable that has no URL, when its own prefix
/// or a matching host variable identifies the intended datastore.
pub(crate) fn prefixed_alias_target<'a>(
    ir: &'a ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    family: Family,
) -> Result<Option<&'a Datastore>, String> {
    let name = effective_secret_name(unit, key);
    let upper = name.to_ascii_uppercase();
    if matches!(upper.as_str(), "DATABASE_DSN" | "REDIS_DSN") {
        return Ok(None);
    }
    let Some(prefix) = connection_prefix(name) else {
        return Ok(None);
    };
    let prefix_upper = prefix.to_ascii_uppercase();
    let qualifier = ["_DATABASE", "_REDIS"]
        .iter()
        .find_map(|suffix| prefix_upper.strip_suffix(suffix))
        .unwrap_or("");

    let mut hosts = Vec::new();
    for (other, value) in &unit.env {
        if let Some(host) = host_prefix(other) {
            let host = host.to_ascii_uppercase();
            if host == prefix_upper && !matches!(host.as_str(), "DATABASE" | "REDIS") {
                if unit.secrets.contains(other) {
                    return Err(
                        "the corresponding host variable is secret and cannot identify the datastore"
                            .to_string(),
                    );
                }
                hosts.push(value.trim());
            }
        }
    }
    hosts.sort_unstable();
    hosts.dedup();

    let compatible = |d: &&Datastore| {
        engine_family(d.engine) == family
            && (family != Family::Relational
                || matches!(d.engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql))
    };
    match hosts.as_slice() {
        [host] => {
            return ir
                .datastores
                .iter()
                .filter(compatible)
                .find(|d| d.name == *host)
                .map(Some)
                .ok_or_else(|| {
                    "the corresponding host variable does not identify a compatible managed datastore"
                        .to_string()
                });
        }
        [] => {}
        _ => {
            return Err(
                "the service defines multiple host variables for this connection".to_string(),
            );
        }
    }

    if qualifier.is_empty() {
        return Ok(None);
    }
    if qualifier
        .split('_')
        .any(|part| matches!(part, "EXTERNAL" | "REMOTE" | "THIRDPARTY" | "LEGACY"))
    {
        return Err("the variable name identifies an external or legacy connection".to_string());
    }
    if is_generic_qualifier(qualifier) {
        return Ok(None);
    }
    let q = normalized_name(qualifier);
    let matches: Vec<&Datastore> = ir
        .datastores
        .iter()
        .filter(compatible)
        .filter(|d| {
            let name = normalized_name(&d.name);
            name == q
                || name == format!("{q}db")
                || name == format!("{q}_db")
                || name == format!("{q}_database")
                || name == format!("{q}_redis")
        })
        .collect();
    match matches.as_slice() {
        [d] => Ok(Some(*d)),
        [] => Ok(None),
        _ => Err("the variable prefix identifies multiple managed datastores".to_string()),
    }
}

fn is_generic_qualifier(qualifier: &str) -> bool {
    matches!(
        qualifier,
        "APP" | "PRIMARY" | "MAIN" | "DEFAULT" | "SPRING" | "APPLICATION"
    )
}

/// A credential-free HTTP or WebSocket URL whose host is another compute service.
pub(crate) fn internal_service_url<'a>(
    ir: &'a ProjectIR,
    unit: &ComputeUnit,
    key: &str,
) -> Option<&'a ComputeUnit> {
    if is_file_secret(unit, key) {
        return None;
    }
    let value = unit.env.get(key)?;
    if value != value.trim() {
        return None;
    }
    let url = single_url(value)?;
    if !matches!(
        url.scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss"
    ) {
        return None;
    }
    let rest = &value[url.scheme.len() + 3..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') || value.contains('\\') {
        return None;
    }
    // Query parameters and fragments may carry credentials. Leave those manual
    // unless every parameter is a recognized non-sensitive value.
    if let Some((_, query)) = value.split_once(['?', '#']) {
        if value.contains('#') {
            return None;
        }
        for parameter in query.split('&').filter(|p| !p.is_empty()) {
            let name = decode_parameter(parameter.split('=').next().unwrap_or(""));
            if !matches!(
                name.as_str(),
                "version" | "format" | "lang" | "locale" | "v"
            ) {
                return None;
            }
        }
    }
    let upper = key.to_ascii_uppercase();
    if [
        "PASS", "SECRET", "TOKEN", "KEY", "CRED", "PWD", "AUTH", "WEBHOOK", "PRIVATE",
    ]
    .iter()
    .any(|part| upper.contains(part))
    {
        return None;
    }
    if url.host == unit.name {
        return None;
    }
    ir.compute
        .iter()
        .find(|target| target.name == url.host && target.kind != crate::ir::ComputeKind::Stateful)
}
