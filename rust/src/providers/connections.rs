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

fn decode_parameter(value: &str) -> String {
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
