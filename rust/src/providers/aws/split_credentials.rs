use super::*;
use crate::providers::connections as common;

fn user_prefix(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    if upper == "PGUSER" {
        return Some("PG".to_string());
    }
    for suffix in ["_USERNAME", "_USER"] {
        if let Some(prefix) = upper.strip_suffix(suffix) {
            return Some(prefix.to_string());
        }
    }
    None
}

fn password_prefix(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    if upper == "PGPASSWORD" {
        return Some("PG".to_string());
    }
    for suffix in ["_PASSWORD", "_PASSWD", "_PASS"] {
        if let Some(prefix) = upper.strip_suffix(suffix) {
            return Some(prefix.to_string());
        }
    }
    None
}

#[derive(Debug)]
pub(super) struct SplitCredentials<'a> {
    pub datastore: &'a Datastore,
    pub user: Option<&'a str>,
    pub password: Option<&'a str>,
}

fn target<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    prefix: &str,
) -> Result<Option<&'a Datastore>, ()> {
    let mut targets: Vec<&str> = Vec::new();
    for (key, value) in &unit.env {
        if host_prefix(key).as_deref() == Some(prefix) {
            if unit.secrets.contains(key) {
                return Err(());
            }
            targets.push(value.trim());
        }
    }
    let has_host = !targets.is_empty();
    for (key, value) in &unit.env {
        let base = effective_secret_name(unit, key);
        if !common::connection_prefix(base).is_some_and(|p| p.eq_ignore_ascii_case(prefix)) {
            continue;
        }
        if is_file_secret(unit, key) {
            if !has_host {
                return Err(());
            }
            continue;
        }
        if let Some(url) = common::single_url(value) {
            if common::overrides_connection_target(value) {
                return Err(());
            }
            targets.push(url.host);
        } else if !value.trim().is_empty() {
            return Err(());
        }
    }
    targets.sort_unstable();
    targets.dedup();
    match targets.as_slice() {
        [] => Ok(None),
        [host] => Ok(ir.datastores.iter().find(|d| {
            d.name == *host
                && matches!(d.engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql)
        })),
        _ => Err(()),
    }
}

fn relevant_prefix(prefix: &str) -> bool {
    common::prefix_family(prefix) == Some(common::Family::Relational)
}

/// Resolve a complete username/password pair for a managed relational database.
pub(super) fn split_credentials<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    key: &str,
) -> Option<(Option<String>, &'a Datastore)> {
    let base = effective_secret_name(unit, key);
    let prefix = user_prefix(base).or_else(|| password_prefix(base))?;
    let pair = pair(ir, unit, &prefix)?;
    if !is_fargate_target(unit) || unit.kind == ComputeKind::Stateful {
        return None;
    }
    let user = pair.user?;
    let password = pair.password?;
    if is_file_secret(unit, user)
        || !(unit.secrets.iter().any(|s| s == password) || is_file_secret(unit, password))
    {
        return None;
    }
    if key == user {
        Some((
            Some(application_username(ir, pair.datastore)),
            pair.datastore,
        ))
    } else if key == password {
        Some((None, pair.datastore))
    } else {
        None
    }
}

fn pair<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    prefix: &str,
) -> Option<SplitCredentials<'a>> {
    if !relevant_prefix(prefix) {
        return None;
    }
    let datastore = target(ir, unit, prefix).ok()??;
    let mut users = Vec::new();
    let mut passwords = Vec::new();
    for key in unit.env.keys() {
        let base = effective_secret_name(unit, key);
        if user_prefix(base).as_deref() == Some(prefix) {
            users.push(key.as_str());
        }
        if password_prefix(base).as_deref() == Some(prefix) {
            passwords.push(key.as_str());
        }
    }
    if users.len() > 1 || passwords.len() > 1 {
        return None;
    }
    Some(SplitCredentials {
        datastore,
        user: users.first().copied(),
        password: passwords.first().copied(),
    })
}

pub(super) fn split_password<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    key: &str,
) -> Option<&'a Datastore> {
    match split_credentials(ir, unit, key) {
        Some((None, datastore)) => Some(datastore),
        _ => None,
    }
}

pub(super) fn split_credential_warnings(ir: &ProjectIR, unit: &ComputeUnit) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut prefixes: Vec<String> = Vec::new();
    for key in unit.env.keys() {
        let base = effective_secret_name(unit, key);
        if let Some(prefix) = user_prefix(base).or_else(|| password_prefix(base))
            && relevant_prefix(&prefix)
            && !prefixes.contains(&prefix)
        {
            prefixes.push(prefix);
        }
    }
    for prefix in prefixes {
        let resolved = target(ir, unit, &prefix);
        let datastore = match resolved {
            Ok(Some(d)) => Some(d),
            Ok(None) => {
                // A host or URL that names an external server leaves these credentials unchanged.
                let explicit = unit.env.keys().any(|key| {
                    host_prefix(key).as_deref() == Some(prefix.as_str())
                        || common::connection_prefix(effective_secret_name(unit, key))
                            .is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
                });
                if explicit {
                    continue;
                }
                None
            }
            Err(()) => None,
        };
        if datastore.is_none()
            && !ir
                .datastores
                .iter()
                .any(|d| matches!(d.engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql))
        {
            continue;
        }
        let keys: Vec<&String> = unit
            .env
            .keys()
            .filter(|key| {
                let base = effective_secret_name(unit, key);
                user_prefix(base).as_deref() == Some(prefix.as_str())
                    || password_prefix(base).as_deref() == Some(prefix.as_str())
            })
            .collect();
        if keys
            .iter()
            .any(|key| split_credentials(ir, unit, key).is_some())
        {
            continue;
        }
        let names = keys
            .iter()
            .map(|key| quote(key))
            .collect::<Vec<_>>()
            .join(", ");
        let requirement = match datastore {
            Some(d) => format!(
                "use the restricted application user {} for datastore {} and supply that user's password",
                quote(&application_username(ir, d)),
                quote(&d.name)
            ),
            None => "identify the intended database with a matching host variable and supply matching database credentials".to_string(),
        };
        warnings.push(format!(
            "{}: database credential variables {} were not translated together; {}",
            quote(&unit.name),
            names,
            requirement
        ));
    }
    warnings
}
