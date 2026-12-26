use super::*;
use crate::providers::connections as common;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConnectionKind {
    Database,
    Redis,
}

impl ConnectionKind {
    fn accepts(self, engine: DatastoreEngine) -> bool {
        match self {
            Self::Database => matches!(engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql),
            Self::Redis => engine == DatastoreEngine::Redis,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::Redis => "Redis",
        }
    }
}

pub(super) fn connection_kind(key: &str) -> Option<ConnectionKind> {
    match common::alias_family(key) {
        Some(common::Family::Relational) => Some(ConnectionKind::Database),
        Some(common::Family::Redis) => Some(ConnectionKind::Redis),
        _ => None,
    }
}

fn scheme_kind(scheme: &str) -> Option<&'static [DatastoreEngine]> {
    match common::scheme_engine(scheme)? {
        DatastoreEngine::Postgres => Some(&[DatastoreEngine::Postgres]),
        DatastoreEngine::Mysql => Some(&[DatastoreEngine::Mysql]),
        DatastoreEngine::Redis => Some(&[DatastoreEngine::Redis]),
        DatastoreEngine::Mongodb | DatastoreEngine::Other => None,
    }
}

pub(super) struct ResolvedConnection<'a> {
    pub datastore: &'a Datastore,
    pub redis_index: Option<String>,
}

fn relational(d: &Datastore) -> bool {
    matches!(d.engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql)
}

fn host_keys(kind: ConnectionKind) -> &'static [&'static str] {
    match kind {
        ConnectionKind::Database => &[
            "DB_HOST",
            "DATABASE_HOST",
            "DB_HOSTNAME",
            "DATABASE_HOSTNAME",
            "POSTGRES_HOST",
            "POSTGRESQL_HOST",
            "POSTGRES_HOSTNAME",
            "PGHOST",
            "MYSQL_HOST",
            "MYSQL_HOSTNAME",
            "MARIADB_HOST",
        ],
        ConnectionKind::Redis => &[
            "REDIS_HOST",
            "REDIS_HOSTNAME",
            "CACHE_HOST",
            "CACHE_HOSTNAME",
        ],
    }
}

fn unique_target<'a>(
    candidates: Vec<&'a Datastore>,
    kind: ConnectionKind,
) -> Result<ResolvedConnection<'a>, String> {
    match common::unique_datastore(candidates) {
        common::Selection::One(datastore) => Ok(ResolvedConnection {
            datastore,
            redis_index: None,
        }),
        common::Selection::None => Err(format!(
            "no managed {} could be identified",
            kind.description()
        )),
        common::Selection::Multiple => Err(format!(
            "multiple {} targets are possible",
            kind.description()
        )),
    }
}

fn from_host<'a>(
    ir: &'a ProjectIR,
    host: &str,
    kind: ConnectionKind,
) -> Result<&'a Datastore, String> {
    ir.datastores
        .iter()
        .find(|d| d.name == host && kind.accepts(d.engine))
        .ok_or_else(|| {
            format!(
                "the configured connection is external or does not identify a compatible managed {}",
                kind.description()
            )
        })
}

fn from_url<'a>(
    ir: &'a ProjectIR,
    value: &str,
    kind: ConnectionKind,
) -> Result<ResolvedConnection<'a>, String> {
    let value = value.trim();
    let invalid = || {
        format!(
            "the original connection value is not a single valid {} URL",
            kind.description()
        )
    };
    let parsed = common::single_url(value).ok_or_else(invalid)?;
    let engines = scheme_kind(parsed.scheme).ok_or_else(invalid)?;
    let datastore = from_host(ir, parsed.host, kind)?;
    if !engines.contains(&datastore.engine) {
        return Err(format!(
            "the connection protocol does not match datastore {}",
            quote(&datastore.name)
        ));
    }
    if common::overrides_connection_target(value) {
        return Err("the connection URL overrides its target through query parameters".to_string());
    }
    let path = parsed.path.trim_start_matches('/');
    if path.contains('/') {
        return Err("the connection URL contains an unsupported database path".to_string());
    }
    let mut redis_index = None;
    if !path.is_empty() {
        if kind == ConnectionKind::Redis {
            if common::numeric_redis_index(path).is_none() {
                return Err("the Redis URL contains an invalid database index".to_string());
            }
            redis_index = Some(path.to_string());
        } else {
            let identity = database_identity(ir, datastore);
            let database = identity
                .database
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| tf_name(&datastore.name));
            if path != database {
                return Err(format!(
                    "the connection URL selects a different database on {}",
                    quote(&datastore.name)
                ));
            }
        }
    }
    Ok(ResolvedConnection {
        datastore,
        redis_index,
    })
}

pub(super) fn resolve<'a>(
    ir: &'a ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    kind: ConnectionKind,
) -> Result<ResolvedConnection<'a>, String> {
    if let Some(value) = unit.env.get(key)
        && crate::topology::secret_file_base(key, value).is_none()
        && !value.trim().is_empty()
    {
        return from_url(ir, value, kind);
    }

    let file_target = common::file_connection_target(
        ir,
        unit,
        key,
        match kind {
            ConnectionKind::Database => common::Family::Relational,
            ConnectionKind::Redis => common::Family::Redis,
        },
    )?;
    let family = match kind {
        ConnectionKind::Database => common::Family::Relational,
        ConnectionKind::Redis => common::Family::Redis,
    };
    if let Some(datastore) = common::prefixed_alias_target(ir, unit, key, family)? {
        if file_target.is_some_and(|d| d.name != datastore.name) {
            return Err(
                "the secret filename and the variable prefix identify different datastores"
                    .to_string(),
            );
        }
        return Ok(ResolvedConnection {
            datastore,
            redis_index: None,
        });
    }
    let mut hosts = Vec::new();
    for (name, value) in &unit.env {
        if host_keys(kind)
            .iter()
            .any(|candidate| name.eq_ignore_ascii_case(candidate))
        {
            hosts.push(from_host(ir, value.trim(), kind)?);
        }
    }
    if !hosts.is_empty() {
        let resolved = unique_target(hosts, kind)?;
        if file_target.is_some_and(|d| d.name != resolved.datastore.name) {
            return Err(
                "the secret filename and the service host variable identify different datastores"
                    .to_string(),
            );
        }
        return Ok(resolved);
    }
    if let Some(datastore) = file_target {
        return Ok(ResolvedConnection {
            datastore,
            redis_index: None,
        });
    }

    let dependencies = common::dependent_datastores(ir, unit, |d| kind.accepts(d.engine));
    if !dependencies.is_empty() {
        return unique_target(dependencies, kind);
    }

    let mut referenced = Vec::new();
    for (name, value) in &unit.env {
        if crate::topology::secret_file_base(name, value).is_some() {
            continue;
        }
        for url in crate::topology::parse_urls(value) {
            let Some(engines) = scheme_kind(url.scheme) else {
                continue;
            };
            if !engines.iter().any(|engine| kind.accepts(*engine)) {
                continue;
            }
            referenced.push(from_host(ir, url.host, kind)?);
        }
    }
    if !referenced.is_empty() {
        return unique_target(referenced, kind);
    }

    unique_target(
        ir.datastores
            .iter()
            .filter(|d| kind.accepts(d.engine))
            .collect(),
        kind,
    )
}

pub(super) fn relational_datastores(ir: &ProjectIR) -> Vec<&Datastore> {
    ir.datastores.iter().filter(|d| relational(d)).collect()
}

fn db_var_suffix(datastore: &Datastore) -> String {
    safe_ident(&datastore.name)
}

/// Use the administrator password variable recorded for this database.
pub(super) fn admin_password_var(ir: &ProjectIR, datastore: &Datastore) -> String {
    crate::credentials::password_var(ProviderId::Azure, ir, datastore)
        .unwrap_or_else(|| "db_password".to_string())
}

pub(super) fn app_password_var(datastore: &Datastore) -> String {
    format!("{}_app_password", db_var_suffix(datastore))
}

pub(super) fn admin_login(ir: &ProjectIR, datastore: &Datastore) -> String {
    database_identity(ir, datastore)
        .username
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "dodeploy".to_string())
}

pub(super) fn database_name(ir: &ProjectIR, datastore: &Datastore) -> String {
    database_identity(ir, datastore)
        .database
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| tf_name(&datastore.name))
}

pub(super) fn application_login(ir: &ProjectIR, datastore: &Datastore) -> String {
    let admin = admin_login(ir, datastore);
    if admin.eq_ignore_ascii_case("dodeploy_app") {
        "dodeploy_application".to_string()
    } else {
        "dodeploy_app".to_string()
    }
}

pub(super) fn restricted_database_users(ir: &ProjectIR) -> bool {
    ir.meta.budget == Budget::Production
}

pub(super) fn database_dsn(ir: &ProjectIR, datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    let (username, password) = if restricted_database_users(ir) {
        (
            application_login(ir, datastore),
            app_password_var(datastore),
        )
    } else {
        (
            admin_login(ir, datastore),
            admin_password_var(ir, datastore),
        )
    };
    let database = database_name(ir, datastore);
    let (scheme, server_type, port, suffix) = if datastore.engine == DatastoreEngine::Mysql {
        ("mysql", "azurerm_mysql_flexible_server", 3306, "")
    } else {
        (
            "postgres",
            "azurerm_postgresql_flexible_server",
            5432,
            "?sslmode=require",
        )
    };
    template_string(&[
        TemplatePart::Literal(format!("{scheme}://{username}:")),
        TemplatePart::Expr(format!("urlencode(var.{password})")),
        TemplatePart::Literal("@".to_string()),
        TemplatePart::Expr(format!("{server_type}.{label}.fqdn")),
        TemplatePart::Literal(format!(":{port}/{database}{suffix}")),
    ])
}

pub(super) fn redis_dsn(datastore: &Datastore, index: Option<&str>) -> String {
    let label = tf_name(&datastore.name);
    template_string(&[
        TemplatePart::Literal("rediss://:".to_string()),
        TemplatePart::Expr(format!(
            "urlencode(azurerm_redis_cache.{label}.primary_access_key)"
        )),
        TemplatePart::Literal("@".to_string()),
        TemplatePart::Expr(format!("azurerm_redis_cache.{label}.hostname")),
        TemplatePart::Literal(format!(":6380/{}", index.unwrap_or("0"))),
    ])
}

/// Decide whether a direct (non-file) secret should be synthesized.
/// Preserve user-supplied secrets when there is no managed target and no URL.
pub(super) fn direct_connection(ir: &ProjectIR, unit: &ComputeUnit, key: &str) -> bool {
    let Some(kind) = connection_kind(key) else {
        return false;
    };
    let Some(value) = unit.env.get(key) else {
        return false;
    };
    if value.contains("://") {
        return true;
    }
    value.trim().is_empty() && ir.datastores.iter().any(|d| kind.accepts(d.engine))
}

/// Rewrite a credential-free internal service URL while retaining secret storage.
pub(super) fn service_secret(ir: &ProjectIR, unit: &ComputeUnit, key: &str) -> Option<String> {
    let target = common::internal_service_url(ir, unit, key)?;
    service_rewrite_target(ir, unit, &target.name)?;
    let original = &unit.env[key];
    let rewritten = rewrite_urls(ir, unit, original);
    (rewritten != quote(original)).then_some(rewritten)
}

pub(super) fn synthesize(
    ir: &ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    base: &str,
    used_vars: &mut IndexSet<String>,
) -> (String, Option<String>) {
    if let Some(kind) = connection_kind(base)
        && let Ok(resolved) = resolve(ir, unit, key, kind)
        && let Ok(options) = resolved_options(unit, key, resolved.datastore)
    {
        let mut value = match kind {
            ConnectionKind::Database => database_dsn(ir, resolved.datastore),
            ConnectionKind::Redis => redis_dsn(resolved.datastore, resolved.redis_index.as_deref()),
        };
        let default_query = if resolved.datastore.engine == DatastoreEngine::Postgres {
            "?sslmode=require"
        } else {
            ""
        };
        if options.query != default_query
            && let Some(prefix) = value.strip_suffix(&format!("{default_query}\""))
        {
            let quoted = quote(&options.query);
            value = format!("{prefix}{}\"", &quoted[1..quoted.len() - 1]);
        }
        return (value, None);
    }
    let variable = unique_var_name(&secret_var_base(&unit.name, base), used_vars);
    (format!("var.{variable}"), Some(variable))
}

pub(super) fn resolved_options(
    unit: &ComputeUnit,
    key: &str,
    datastore: &Datastore,
) -> Result<crate::providers::connection_options::Options, String> {
    let original = if common::is_file_secret(unit, key) {
        None
    } else {
        unit.env.get(key).map(String::as_str)
    };
    crate::providers::connection_options::connection_options(datastore.engine, original)
}

pub(super) fn needs_database_ca(ir: &ProjectIR, unit: &ComputeUnit) -> bool {
    unit.env.keys().any(|key| {
        let base = common::effective_secret_name(unit, key);
        let synthesized = common::is_file_secret(unit, key)
            || (unit.secrets.contains(key) && direct_connection(ir, unit, key));
        synthesized
            && connection_kind(base).is_some_and(|kind| {
                resolve(ir, unit, key, kind).is_ok_and(|resolved| {
                    resolved_options(unit, key, resolved.datastore)
                        .is_ok_and(|options| options.verifies_certificate)
                })
            })
    })
}

pub(super) fn service_host_parts(target: &ComputeUnit) -> Vec<TemplatePart> {
    let label = tf_name(&target.name);
    let short = bounded_cloud_name(&label, CONTAINER_APP_MAX_LABEL);
    let internal = if public_tcp_port(target).is_some() {
        "."
    } else {
        ".internal."
    };
    vec![
        TemplatePart::Expr("local.container_app_prefix".to_string()),
        TemplatePart::Literal(format!("-{short}{internal}")),
        TemplatePart::Expr("azurerm_container_app_environment.main.default_domain".to_string()),
    ]
}

pub(super) fn datastore_endpoint(datastore: &Datastore) -> Option<(String, u16)> {
    let label = tf_name(&datastore.name);
    match datastore.engine {
        DatastoreEngine::Postgres => Some((
            format!("azurerm_postgresql_flexible_server.{label}.fqdn"),
            5432,
        )),
        DatastoreEngine::Mysql => {
            Some((format!("azurerm_mysql_flexible_server.{label}.fqdn"), 3306))
        }
        DatastoreEngine::Redis => Some((format!("azurerm_redis_cache.{label}.hostname"), 6380)),
        DatastoreEngine::Mongodb | DatastoreEngine::Other => None,
    }
}

enum Endpoint<'a> {
    Datastore(&'a Datastore),
    Service(&'a ComputeUnit),
}

fn endpoint<'a>(ir: &'a ProjectIR, host: &str) -> Option<Endpoint<'a>> {
    if let Some(d) = ir.datastores.iter().find(|d| d.name == host) {
        return datastore_endpoint(d).map(|_| Endpoint::Datastore(d));
    }
    ir.compute
        .iter()
        .find(|c| {
            c.name == host && c.kind != ComputeKind::Stateful && ingress_target_port(c).is_some()
        })
        .map(Endpoint::Service)
}

use common::{host_prefix, port_prefix};

fn same_prefix(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn paired_host<'a>(unit: &'a ComputeUnit, port_key: &str) -> Option<(&'a String, &'a String)> {
    let prefix = port_prefix(port_key)?;
    // A standalone PORT normally specifies the port on which this service listens.
    if prefix.is_empty() {
        return None;
    }
    unit.env
        .iter()
        .find(|(key, _)| host_prefix(key).is_some_and(|p| same_prefix(p, prefix)))
}

fn inferred_port_target<'a>(
    ir: &'a ProjectIR,
    unit: &ComputeUnit,
    key: &str,
) -> Option<&'a Datastore> {
    let kind = match key.to_ascii_uppercase().as_str() {
        "DB_PORT" | "DATABASE_PORT" | "POSTGRES_PORT" | "POSTGRESQL_PORT" | "PGPORT"
        | "MYSQL_PORT" | "MARIADB_PORT" => ConnectionKind::Database,
        "REDIS_PORT" | "CACHE_PORT" => ConnectionKind::Redis,
        _ => return None,
    };
    // Only rewrite a port that describes a client connection to a managed datastore.
    let resolved = resolve(ir, unit, "", kind).ok()?;
    let upper = key.to_ascii_uppercase();
    if (upper.starts_with("POSTGRES") || upper == "PGPORT")
        && resolved.datastore.engine != DatastoreEngine::Postgres
    {
        return None;
    }
    if (upper.starts_with("MYSQL") || upper.starts_with("MARIADB"))
        && resolved.datastore.engine != DatastoreEngine::Mysql
    {
        return None;
    }
    Some(resolved.datastore)
}

fn endpoint_port(target: &Endpoint<'_>) -> u16 {
    match target {
        Endpoint::Datastore(d) => datastore_endpoint(d).map(|(_, p)| p).unwrap_or(0),
        Endpoint::Service(_) => 443,
    }
}

fn local_ports(target: &Endpoint<'_>) -> Vec<u16> {
    match target {
        Endpoint::Datastore(d) => match d.engine {
            DatastoreEngine::Postgres => vec![5432],
            DatastoreEngine::Mysql => vec![3306],
            DatastoreEngine::Redis => vec![6379, 6380],
            _ => vec![],
        },
        Endpoint::Service(c) => ingress_target_port(c).into_iter().collect(),
    }
}

pub(super) fn env_value(ir: &ProjectIR, unit: &ComputeUnit, key: &str, value: &str) -> String {
    if host_prefix(key).is_some()
        && let Some(target) = endpoint(ir, value.trim())
    {
        return match target {
            Endpoint::Datastore(d) => {
                let (expr, _) = datastore_endpoint(d).expect("supported datastore");
                expr
            }
            Endpoint::Service(c) => template_string(&service_host_parts(c)),
        };
    }
    if port_prefix(key).is_some() {
        if let Some((_, host)) = paired_host(unit, key) {
            if let Some(target) = endpoint(ir, host.trim()) {
                return quote(&endpoint_port(&target).to_string());
            }
        } else if let Some(d) = inferred_port_target(ir, unit, key) {
            let (_, port) = datastore_endpoint(d).expect("supported datastore");
            return quote(&port.to_string());
        }
    }
    if !common::is_non_network_key(key)
        && !value.contains("://")
        && let Some(addresses) = rewrite_address_list(ir, unit, value)
    {
        return addresses;
    }
    rewrite_env_value(ir, unit, value)
}

fn rewrite_address_list(ir: &ProjectIR, unit: &ComputeUnit, value: &str) -> Option<String> {
    let mut parts = Vec::new();
    let mut changed = false;
    let mut start = 0;
    for (index, ch) in value
        .char_indices()
        .chain(std::iter::once((value.len(), ',')))
    {
        if index != value.len() && ch != ',' && ch != ';' {
            continue;
        }
        let part = &value[start..index];
        let trimmed = part.trim();
        let target = common::bare_host_port(trimmed)
            .filter(|(host, _)| *host != unit.name)
            .and_then(|(host, _)| endpoint(ir, host));
        if let Some(target) = target {
            let leading = &part[..part.len() - part.trim_start().len()];
            let trailing = &part[part.trim_end().len()..];
            parts.push(TemplatePart::Literal(leading.to_string()));
            match target {
                Endpoint::Datastore(d) => {
                    let (expr, _) = datastore_endpoint(d).expect("supported datastore");
                    parts.push(TemplatePart::Expr(expr));
                }
                Endpoint::Service(c) => parts.extend(service_host_parts(c)),
            }
            parts.push(TemplatePart::Literal(format!(
                ":{}{}",
                endpoint_port(&target),
                trailing
            )));
            changed = true;
        } else {
            parts.push(TemplatePart::Literal(part.to_string()));
        }
        if index < value.len() {
            parts.push(TemplatePart::Literal(ch.to_string()));
        }
        start = index + ch.len_utf8();
    }
    changed.then(|| template_string(&parts))
}

fn port_matches(parsed: &crate::topology::ParsedUrl<'_>, target: &ComputeUnit) -> bool {
    match parsed.port {
        Some(port) => ingress_target_port(target) == Some(port),
        None => true,
    }
}

pub(super) fn rewrite_urls(ir: &ProjectIR, unit: &ComputeUnit, value: &str) -> String {
    let mut parts = Vec::new();
    let mut last = 0;
    let mut offset = 0;
    let mut changed = false;
    while offset < value.len() {
        let Some((rel_start, rel_end)) = find_url_span(&value[offset..]) else {
            break;
        };
        let start = offset + rel_start;
        let end = offset + rel_end;
        offset = end;
        let token = &value[start..end];
        let Some(parsed) = crate::topology::parse_url(token) else {
            continue;
        };
        let Some(target) = service_rewrite_target(ir, unit, parsed.host) else {
            continue;
        };
        let scheme = match parsed.scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => "https://",
            "ws" | "wss" => "wss://",
            _ => continue,
        };
        if start > last {
            parts.push(TemplatePart::Literal(value[last..start].to_string()));
        }
        parts.push(TemplatePart::Literal(scheme.to_string()));
        let suffix = url_suffix(token);
        let authority = &token[parsed.scheme.len() + 3..token.len() - suffix.len()];
        if let Some((userinfo, _)) = authority.rsplit_once('@') {
            parts.push(TemplatePart::Literal(format!("{userinfo}@")));
        }
        parts.extend(service_host_parts(target));
        if !suffix.is_empty() && suffix != "/" {
            parts.push(TemplatePart::Literal(suffix.to_string()));
        }
        last = end;
        changed = true;
    }
    if !changed {
        return quote(value);
    }
    if last < value.len() {
        parts.push(TemplatePart::Literal(value[last..].to_string()));
    }
    template_string(&parts)
}

pub(super) struct Pending {
    pub file: &'static str,
    pub message: String,
}

fn pending(items: &mut Vec<Pending>, file: &'static str, message: String) {
    if !items.iter().any(|item| item.message == message) {
        items.push(Pending { file, message });
    }
}

pub(super) fn todo(message: &str) -> String {
    let single_line = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    format!("# TODO(dodeploy): {single_line}")
}

/// Collect manual requirements and connection diagnostics without exposing secret values.
pub(super) fn connection_issues(ir: &ProjectIR) -> Vec<Pending> {
    let mut items = Vec::new();
    for unit in ir
        .compute
        .iter()
        .filter(|unit| unit.kind != ComputeKind::Stateful)
    {
        let service = quote(&unit.name);
        let mut seen = IndexSet::new();
        for (key, value) in &unit.env {
            let file_base = crate::topology::secret_file_base(key, value);
            let (base, synthesize) = if let Some(base) = file_base {
                if !seen.insert(base.to_string()) {
                    continue;
                }
                pending(
                    &mut items,
                    "compute.tf",
                    format!(
                        "service {service}: {} translated from a file secret to environment variable {}; confirm the application reads {}, or mount the original secret file; the AzureRM 4 provider does not support mounting individual secrets at arbitrary file paths",
                        quote(key),
                        quote(base),
                        quote(base)
                    ),
                );
                (base, true)
            } else if unit.secrets.contains(key) {
                (key.as_str(), direct_connection(ir, unit, key))
            } else {
                (key.as_str(), false)
            };
            if synthesize
                && let Some(kind) = connection_kind(base)
                && let Err(reason) = resolve(ir, unit, key, kind).and_then(|resolved| {
                    let options = resolved_options(unit, key, resolved.datastore)?;
                    if options.upgraded_tls {
                        pending(
                            &mut items,
                            "compute.tf",
                            format!(
                                "service {service} env {}: requested a weaker TLS mode; the generated connection requires TLS",
                                quote(key)
                            ),
                        );
                    }
                    if options.verifies_certificate
                        && (options.custom_ca_path
                            || resolved.datastore.engine != DatastoreEngine::Postgres)
                    {
                        pending(
                            &mut items,
                            "compute.tf",
                            format!(
                                "service {service} env {}: configure the database client to use the mounted CA certificate at {}",
                                quote(key),
                                crate::providers::connection_options::CA_PATH
                            ),
                        );
                    }
                    Ok(())
                })
            {
                pending(
                    &mut items,
                    "compute.tf",
                    format!(
                        "service {service} env {}: {reason}; supply the connection through the generated sensitive variable, or specify one managed datastore",
                        quote(key)
                    ),
                );
            }
        }

        let bindings = secret_bindings(ir, unit);
        for (key, value) in &unit.env {
            if crate::topology::secret_file_base(key, value).is_some() {
                continue;
            }
            let is_secret = unit.secrets.contains(key)
                || bindings.iter().any(|binding| binding.env_name == *key);
            if is_secret {
                let generated = bindings
                    .iter()
                    .any(|binding| binding.env_name == *key && binding.variable.is_none());
                if !generated && connection_kind(key).is_none() {
                    for url in crate::topology::parse_urls(value) {
                        if let Some(name) = known_name(ir, unit, url.host) {
                            pending(
                                &mut items,
                                "compute.tf",
                                format!(
                                    "service {service} secret env {} refers to Compose service {}; supply the deployed connection value",
                                    quote(key),
                                    quote(name)
                                ),
                            );
                        }
                    }
                }
                continue;
            }

            if host_prefix(key).is_some() && endpoint(ir, value.trim()).is_some() {
                continue;
            }
            if port_prefix(key).is_some() {
                let target = if let Some((_, host)) = paired_host(unit, key) {
                    endpoint(ir, host.trim())
                } else {
                    inferred_port_target(ir, unit, key).map(Endpoint::Datastore)
                };
                if let Some(target) = target {
                    let original = value.trim().parse::<u16>().ok();
                    if !original.is_some_and(|p| local_ports(&target).contains(&p)) {
                        pending(
                            &mut items,
                            "compute.tf",
                            format!(
                                "service {service} env {}: original port differs from the target endpoint; verify the rewritten port {}",
                                quote(key),
                                endpoint_port(&target)
                            ),
                        );
                    }
                    continue;
                }
            }

            for url in crate::topology::parse_urls(value) {
                let Some(name) = known_name(ir, unit, url.host) else {
                    continue;
                };
                let target = service_rewrite_target(ir, unit, url.host);
                let scheme = url.scheme.to_ascii_lowercase();
                let supported = matches!(scheme.as_str(), "http" | "https" | "ws" | "wss");
                let message = match target {
                    Some(target) if supported && !port_matches(&url, target) => Some(format!(
                        "service {service} env {}: URL uses port {}, but service {} exposes ingress port {}; verify the connection",
                        quote(key),
                        url.port.unwrap_or_default(),
                        quote(name),
                        ingress_target_port(target).unwrap_or_default()
                    )),
                    Some(_) if supported => None,
                    Some(_) => Some(format!(
                        "service {service} env {}: unsupported protocol {} for service {}; configure this connection manually",
                        quote(key),
                        quote(url.scheme),
                        quote(name)
                    )),
                    None => Some(format!(
                        "service {service} env {}: retains a reference to Compose service {}; configure the deployed endpoint manually",
                        quote(key),
                        quote(name)
                    )),
                };
                if let Some(message) = message {
                    pending(&mut items, "compute.tf", message);
                }
            }
        }

        for (key, value) in &unit.env {
            use crate::providers::references::{self, Rendered};

            if crate::topology::secret_file_base(key, value).is_some() {
                continue;
            }
            let binding = bindings.iter().find(|binding| binding.env_name == *key);
            let secret = unit.secrets.contains(key) || binding.is_some();
            let rendered = if secret {
                match binding {
                    Some(binding) if binding.variable.is_none() => {
                        references::hcl_text(&binding.value)
                            .map(Rendered::Text)
                            .unwrap_or(Rendered::Generated)
                    }
                    _ => Rendered::Manual,
                }
            } else {
                references::hcl_text(&env_value(ir, unit, key, value))
                    .map(Rendered::Text)
                    .unwrap_or(Rendered::Generated)
            };

            let prefixes = [
                format!("service {service} env {}:", quote(key)),
                format!("service {service} secret env {} ", quote(key)),
            ];
            let existing: Vec<String> = items
                .iter()
                .filter(|item| {
                    prefixes
                        .iter()
                        .any(|prefix| item.message.starts_with(prefix))
                })
                .map(|item| item.message.clone())
                .collect();
            for message in references::issues(ir, unit, key, value, secret, &rendered) {
                let duplicate = existing.iter().any(|old| {
                    if message.contains("loopback address") {
                        return secret && matches!(rendered, Rendered::Manual);
                    }
                    if let Some(name) = ir
                        .compute
                        .iter()
                        .map(|c| c.name.as_str())
                        .chain(ir.datastores.iter().map(|d| d.name.as_str()))
                        .find(|name| message.contains(&format!("Compose service {}", quote(name))))
                    {
                        old.contains(&format!("service {}", quote(name)))
                            || (secret && matches!(rendered, Rendered::Manual))
                    } else {
                        secret && matches!(rendered, Rendered::Manual)
                    }
                });
                if !duplicate {
                    pending(&mut items, "compute.tf", message);
                }
            }

            if !secret && !common::is_non_network_key(key) && !value.contains("://") {
                for part in value.split([',', ';']) {
                    if let Some((host, port)) = common::bare_host_port(part)
                        && let Some(target) = service_rewrite_target(ir, unit, host)
                        && ingress_target_port(target) != Some(port)
                    {
                        pending(
                            &mut items,
                            "compute.tf",
                            format!(
                                "service {service} env {}: address uses port {}, but service {} exposes ingress port {}; verify the connection",
                                quote(key),
                                port,
                                quote(host),
                                ingress_target_port(target).unwrap_or_default()
                            ),
                        );
                    }
                }
            }
        }
    }
    items
}

fn known_name<'a>(ir: &'a ProjectIR, unit: &ComputeUnit, host: &str) -> Option<&'a str> {
    if host == unit.name {
        return None;
    }
    ir.datastores
        .iter()
        .map(|d| d.name.as_str())
        .chain(ir.compute.iter().map(|c| c.name.as_str()))
        .find(|name| *name == host)
}
