use super::*;
use crate::providers::connections as common;
use crate::topology::{ParsedUrl, parse_urls};

pub(super) use common::{
    effective_secret_name, is_file_secret, secret_conflicts, unit_secret_keys,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ConnectionKind {
    Relational,
    Redis,
    Mongo,
}

pub(super) fn connection_kind(env_name: &str) -> Option<ConnectionKind> {
    match common::alias_family(env_name) {
        Some(common::Family::Relational) => Some(ConnectionKind::Relational),
        Some(common::Family::Redis) => Some(ConnectionKind::Redis),
        _ => None,
    }
}

impl ConnectionKind {
    fn accepts(self, engine: DatastoreEngine) -> bool {
        match self {
            Self::Relational => {
                matches!(engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql)
            }
            Self::Redis => engine == DatastoreEngine::Redis,
            Self::Mongo => matches!(engine, DatastoreEngine::Mongodb | DatastoreEngine::Other),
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
            Self::Mongo => &["MONGO", "MONGODB"],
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
    match common::scheme_engine(base) {
        Some(DatastoreEngine::Mongodb) => {
            matches!(engine, DatastoreEngine::Mongodb | DatastoreEngine::Other)
        }
        Some(expected) => expected == engine,
        None => false,
    }
}

#[derive(Debug)]
pub(super) struct ResolvedConnection<'a> {
    pub(super) datastore: &'a Datastore,
    pub(super) redis_index: Option<u16>,
}

/// Managed datastore referenced by any URL in an environment value.
fn managed_url_target<'a>(ir: &'a ProjectIR, url: &ParsedUrl<'_>) -> Option<&'a Datastore> {
    ir.datastores
        .iter()
        .find(|datastore| datastore.name == url.host)
}

/// Whether a value contains a datastore URL that points to a managed datastore.
pub(super) fn has_managed_datastore_url(ir: &ProjectIR, value: &str) -> bool {
    parse_urls(value).iter().any(|url| {
        common::url_family(url.scheme).is_some() && managed_url_target(ir, url).is_some()
    })
}

/// Secret keys rendered for an AWS service, including datastore URLs that were
/// originally supplied without credentials.
pub(super) fn aws_secret_keys<'a>(ir: &ProjectIR, unit: &'a ComputeUnit) -> Vec<&'a str> {
    let mut keys = unit_secret_keys(unit);
    for (key, value) in &unit.env {
        if !keys.contains(&key.as_str())
            && !is_file_secret(unit, key)
            && has_managed_datastore_url(ir, value)
        {
            keys.push(key.as_str());
        }
    }
    keys
}

pub(super) fn is_aws_secret(ir: &ProjectIR, unit: &ComputeUnit, key: &str, value: &str) -> bool {
    unit.secrets.contains(&key.to_string())
        || crate::topology::secret_file_base(key, value).is_some()
        || has_managed_datastore_url(ir, value)
}

pub(super) fn resolve_connection<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    key: &str,
) -> Option<Result<ResolvedConnection<'a>, String>> {
    let resolved = resolve_target(ir, unit, key)?;
    Some(resolved.and_then(|connection| {
        resolved_options(unit, key, connection.datastore)?;
        Ok(connection)
    }))
}

pub(super) fn resolved_options(
    unit: &ComputeUnit,
    key: &str,
    datastore: &Datastore,
) -> Result<crate::providers::connection_options::Options, String> {
    let original = if is_file_secret(unit, key) {
        None
    } else {
        unit.env.get(key).map(String::as_str)
    };
    crate::providers::connection_options::connection_options(datastore.engine, original)
}

fn resolve_target<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    key: &str,
) -> Option<Result<ResolvedConnection<'a>, String>> {
    let name = effective_secret_name(unit, key);
    let named_kind = connection_kind(name);
    let kind = match named_kind {
        Some(kind) => Some(kind),
        None => {
            let value = unit.env.get(key)?;
            if is_file_secret(unit, key) || !has_managed_datastore_url(ir, value) {
                return None;
            }
            let Some(url) = common::single_url(value) else {
                return Some(Err(
                    "the original connection value is not a single connection URL".to_string(),
                ));
            };
            match common::url_family(url.scheme) {
                Some(common::Family::Relational) => Some(ConnectionKind::Relational),
                Some(common::Family::Redis) => Some(ConnectionKind::Redis),
                Some(common::Family::Mongo) => Some(ConnectionKind::Mongo),
                None => None,
            }
        }
    }?;
    let value = unit
        .env
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());

    if let Some(value) = value
        && !is_file_secret(unit, key)
    {
        let Some(url) = common::single_url(value) else {
            return Some(Err(
                "the original connection value is not a single connection URL".to_string(),
            ));
        };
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
        if common::overrides_connection_target(value) {
            return Some(Err(
                "the original connection URL overrides its target in query parameters".to_string(),
            ));
        }
        if value.contains('#') {
            return Some(Err(
                "the original connection URL contains an unsupported fragment".to_string(),
            ));
        }
        let path = url.path.strip_prefix('/').unwrap_or(url.path);
        let path = path.strip_suffix('/').unwrap_or(path);
        if path.contains('/') {
            return Some(Err(
                "the original connection URL contains an unsupported database path".to_string(),
            ));
        }
        let mut redis_index = None;
        if kind == ConnectionKind::Redis {
            if !path.is_empty() {
                match common::numeric_redis_index(path).ok_or(()) {
                    Ok(index) if index <= 15 => redis_index = Some(index),
                    _ => {
                        return Some(Err(
                            "the Redis URL specifies an unsupported database index".to_string()
                        ));
                    }
                }
            }
        } else if kind != ConnectionKind::Mongo
            && let Some(database) = url.database
        {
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

    let file_target = match common::file_connection_target(
        ir,
        unit,
        key,
        match kind {
            ConnectionKind::Relational => common::Family::Relational,
            ConnectionKind::Redis => common::Family::Redis,
            ConnectionKind::Mongo => common::Family::Mongo,
        },
    ) {
        Ok(target) => target,
        Err(reason) => return Some(Err(reason)),
    };

    let candidates: Vec<&Datastore> = ir
        .datastores
        .iter()
        .filter(|datastore| kind.accepts(datastore.engine))
        .collect();

    let family = match kind {
        ConnectionKind::Relational => common::Family::Relational,
        ConnectionKind::Redis => common::Family::Redis,
        ConnectionKind::Mongo => common::Family::Mongo,
    };
    match common::prefixed_alias_target(ir, unit, key, family) {
        Ok(Some(datastore)) => {
            if file_target.is_some_and(|d| d.name != datastore.name) {
                return Some(Err(
                    "the secret filename and the variable prefix identify different datastores"
                        .to_string(),
                ));
            }
            return Some(Ok(ResolvedConnection {
                datastore,
                redis_index: None,
            }));
        }
        Ok(None) => {}
        Err(reason) => return Some(Err(reason)),
    }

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
        if file_target.is_some_and(|datastore| datastore.name != hints[0]) {
            return Some(Err(
                "the secret filename and the service host variable identify different datastores"
                    .to_string(),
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

    if let Some(datastore) = file_target {
        return Some(Ok(ResolvedConnection {
            datastore,
            redis_index: None,
        }));
    }

    let dependencies = common::dependent_datastores(ir, unit, |d| kind.accepts(d.engine));
    let selected = if dependencies.is_empty() {
        match common::unique_datastore(candidates) {
            common::Selection::One(only) => Ok(only),
            common::Selection::None => {
                Err("no compatible managed datastore is declared".to_string())
            }
            common::Selection::Multiple => Err(
                "multiple compatible datastores exist and the service does not identify one"
                    .to_string(),
            ),
        }
    } else {
        match common::unique_datastore(dependencies) {
            common::Selection::One(only) => Ok(only),
            _ => Err("the service depends on multiple compatible datastores".to_string()),
        }
    };
    Some(selected.map(|datastore| ResolvedConnection {
        datastore,
        redis_index: None,
    }))
}

pub(super) fn host_prefix(key: &str) -> Option<String> {
    common::host_prefix(key).map(str::to_ascii_uppercase)
}

fn port_prefix(key: &str) -> Option<String> {
    common::port_prefix(key).map(str::to_ascii_uppercase)
}

pub(super) fn discovery_service_name(name: &str) -> String {
    let label = tf_name(name);
    if label.len() <= 63 {
        return label;
    }
    let hash = short_hash(&label);
    let stem = label[..63 - hash.len() - 1].trim_end_matches('-');
    format!("{stem}-{hash}")
}

pub(super) fn discovery_collision_error(ir: &ProjectIR) -> Option<String> {
    let mut seen: IndexMap<String, &str> = IndexMap::new();
    for unit in &ir.compute {
        let name = discovery_service_name(&unit.name);
        if let Some(previous) = seen.insert(name.clone(), unit.name.as_str())
            && previous != unit.name
        {
            return Some(format!(
                "service names {} and {} produce the same AWS discovery name {}; rename one of them",
                quote(previous),
                quote(&unit.name),
                quote(&name)
            ));
        }
    }
    if uses_ec2_network(ir) {
        for &a in &ec2_unit_indices(ir) {
            for &b in &ec2_unit_indices(ir) {
                let first = &ir.compute[a];
                let second = &ir.compute[b];
                if a != b && docker_name(&first.name).eq_ignore_ascii_case(&ec2_address(second)) {
                    return Some(format!(
                        "EC2 service names {} and {} produce conflicting Docker network names; rename one of them",
                        quote(&first.name),
                        quote(&second.name)
                    ));
                }
            }
        }
    }
    None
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
    pub(super) fn literal_text(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Literal(text) => out.push_str(text),
                Part::Expr(_) => out.push('\0'),
            }
        }
        out
    }

    pub(super) fn literal(value: &str) -> Self {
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PortTarget<'a> {
    Managed(&'a str),
    External,
    Ambiguous,
}

fn engine_matches_prefix(prefix: &str, engine: DatastoreEngine) -> bool {
    match prefix {
        "POSTGRES" | "POSTGRESQL" | "PG" => engine == DatastoreEngine::Postgres,
        "MYSQL" | "MARIADB" => engine == DatastoreEngine::Mysql,
        _ => true,
    }
}

/// Find the connection URLs corresponding to a port variable without a paired host.
fn port_url_target<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    prefix: &str,
    kind: ConnectionKind,
) -> Option<PortTarget<'a>> {
    let family = match kind {
        ConnectionKind::Relational => common::Family::Relational,
        ConnectionKind::Redis => common::Family::Redis,
        ConnectionKind::Mongo => common::Family::Mongo,
    };
    let mut exact = Vec::new();
    let mut generic = Vec::new();
    let mut other = Vec::new();

    for (key, value) in &unit.env {
        let base = effective_secret_name(unit, key);
        let Some(url_prefix) = common::connection_prefix(base) else {
            continue;
        };
        let upper = url_prefix.to_ascii_uppercase();
        let is_exact = upper == prefix;
        let is_generic = kind.hint_prefixes().contains(&upper.as_str());
        let file = is_file_secret(unit, key);

        let target = if file || (value.trim().is_empty() && unit.secrets.contains(key)) {
            if common::prefix_family(&upper) != Some(family) {
                continue;
            }
            match resolve_target(ir, unit, key) {
                Some(Ok(resolved)) => PortTarget::Managed(resolved.datastore.name.as_str()),
                _ => {
                    if is_exact || is_generic {
                        PortTarget::Ambiguous
                    } else {
                        continue;
                    }
                }
            }
        } else {
            let urls = parse_urls(value);
            let matching: Vec<_> = urls
                .iter()
                .filter(|url| common::url_family(url.scheme) == Some(family))
                .collect();
            if matching.is_empty() {
                continue;
            }
            if urls.len() != 1 {
                if is_exact || is_generic {
                    PortTarget::Ambiguous
                } else {
                    continue;
                }
            } else {
                let url = matching[0];
                let engine = common::scheme_engine(
                    url.scheme
                        .to_ascii_lowercase()
                        .split('+')
                        .next()
                        .unwrap_or(""),
                );
                if engine.is_some_and(|engine| !engine_matches_prefix(prefix, engine)) {
                    continue;
                }
                match ir.datastores.iter().find(|d| d.name == url.host) {
                    Some(datastore) if scheme_matches(url.scheme, datastore.engine) => {
                        if common::overrides_connection_target(value) {
                            PortTarget::Ambiguous
                        } else {
                            PortTarget::Managed(datastore.name.as_str())
                        }
                    }
                    Some(_) => PortTarget::Ambiguous,
                    None => PortTarget::External,
                }
            }
        };

        if is_exact {
            exact.push(target);
        } else if is_generic {
            generic.push(target);
        } else {
            other.push(target);
        }
    }

    let selected = if !exact.is_empty() {
        exact
    } else if !generic.is_empty() {
        generic
    } else if !other.is_empty() {
        // A differently prefixed connection may describe this port. Use it only
        // when every such connection identifies the same external or managed target.
        other
    } else {
        return None;
    };

    let first = selected[0];
    if selected.iter().all(|target| *target == first) {
        Some(first)
    } else {
        Some(PortTarget::Ambiguous)
    }
}

fn port_family(prefix: &str) -> Option<ConnectionKind> {
    if ConnectionKind::Relational.hint_prefixes().contains(&prefix) {
        Some(ConnectionKind::Relational)
    } else if ConnectionKind::Redis.hint_prefixes().contains(&prefix) {
        Some(ConnectionKind::Redis)
    } else {
        None
    }
}

fn standalone_port_target<'a>(
    ir: &'a ProjectIR,
    unit: &'a ComputeUnit,
    prefix: &str,
) -> Option<&'a Datastore> {
    if let Some(kind) = port_family(prefix)
        && let Some(target) = port_url_target(ir, unit, prefix, kind)
    {
        return match target {
            PortTarget::Managed(name) => ir.datastores.iter().find(|d| {
                d.name == name && kind.accepts(d.engine) && engine_matches_prefix(prefix, d.engine)
            }),
            PortTarget::External | PortTarget::Ambiguous => None,
        };
    }
    inferred_standalone_port_target(ir, unit, prefix)
}

pub(super) fn standalone_port_warnings(ir: &ProjectIR) -> Vec<String> {
    let mut warnings = Vec::new();
    for unit in &ir.compute {
        for key in unit.env.keys() {
            if unit.secrets.contains(key) || is_file_secret(unit, key) {
                continue;
            }
            let Some(prefix) = port_prefix(key) else {
                continue;
            };
            if prefix.is_empty() || paired_host(unit, &prefix).is_some() {
                continue;
            }
            let Some(kind) = port_family(&prefix) else {
                continue;
            };
            let ambiguous = match port_url_target(ir, unit, &prefix, kind) {
                Some(PortTarget::Ambiguous) => true,
                Some(PortTarget::Managed(_)) => standalone_port_target(ir, unit, &prefix).is_none(),
                Some(PortTarget::External) => false,
                None => {
                    standalone_port_target(ir, unit, &prefix).is_none()
                        && ir.datastores.iter().any(|d| kind.accepts(d.engine))
                }
            };
            if ambiguous {
                warnings.push(format!(
                    "{}: {} retains its original port because the corresponding datastore is unclear; set a matching host variable or configure the intended port",
                    quote(&unit.name),
                    quote(key)
                ));
            }
        }
    }
    warnings
}

fn inferred_standalone_port_target<'a>(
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

fn push_compute_address(out: &mut EnvValue, target: &ComputeUnit, address: &ComputeAddress) {
    match address {
        ComputeAddress::CloudMap => {
            out.push_literal(&format!("{}.", discovery_service_name(&target.name)));
            out.push_expr("local.dodeploy_project");
            out.push_literal(".local");
        }
        ComputeAddress::Docker(name) => out.push_literal(name),
        ComputeAddress::AppRunner(expr) => out.push_expr(expr),
        ComputeAddress::Manual(_) => {}
    }
}

fn mapped_compute_port(target: &ComputeUnit, port: u16) -> u16 {
    if target.ports.iter().any(|item| item.container == port) {
        return port;
    }
    let mapped: Vec<u16> = target
        .ports
        .iter()
        .filter(|item| item.host == Some(port))
        .map(|item| item.container)
        .collect();
    match mapped.as_slice() {
        [only] => *only,
        _ => port,
    }
}

/// Rewrite a comma- or semicolon-separated list of bare host:port addresses.
fn translate_address_list(ir: &ProjectIR, unit: &ComputeUnit, value: &str) -> Option<EnvValue> {
    let mut out = EnvValue::default();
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
        let mut replaced = false;
        if let Some((host, port)) = common::bare_host_port(trimmed)
            && host != unit.name
        {
            let leading = &part[..part.len() - part.trim_start().len()];
            let trailing = &part[part.trim_end().len()..];
            let mut item = EnvValue::default();
            if let Some(datastore) = ir.datastores.iter().find(|d| d.name == host) {
                item.push_expr(&datastore_host(datastore));
                item.push_literal(&format!(":{}", datastore_port(datastore.engine)));
                replaced = true;
            } else if let Some(target) = ir.compute.iter().find(|c| c.name == host) {
                let address = compute_address(ir, unit, target);
                if !matches!(address, ComputeAddress::Manual(_)) {
                    push_compute_address(&mut item, target, &address);
                    let port = if matches!(address, ComputeAddress::AppRunner(_)) {
                        443
                    } else {
                        mapped_compute_port(target, port)
                    };
                    item.push_literal(&format!(":{port}"));
                    replaced = true;
                }
            }
            if replaced {
                out.push_literal(leading);
                out.parts.extend(item.parts);
                out.push_literal(trailing);
                changed = true;
            }
        }
        if !replaced {
            out.push_literal(part);
        }
        if index < value.len() {
            out.push_literal(&ch.to_string());
        }
        start = index + ch.len_utf8();
    }
    changed.then_some(out)
}

pub(super) fn translate_env(
    ir: &ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    value: &str,
) -> EnvValue {
    if let Some((username, _)) = split_credentials(ir, unit, key)
        && let Some(username) = username
    {
        return EnvValue::literal(&username);
    }

    if host_prefix(key).is_some() {
        match host_target(ir, unit, value) {
            Some(Target::Datastore(datastore)) => {
                let mut out = EnvValue::default();
                out.push_expr(&datastore_host(datastore));
                return out;
            }
            Some(Target::Compute(target)) => {
                let address = compute_address(ir, unit, target);
                if !matches!(address, ComputeAddress::Manual(_)) {
                    let mut out = EnvValue::default();
                    push_compute_address(&mut out, target, &address);
                    return out;
                }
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
                    if matches!(
                        compute_address(ir, unit, target),
                        ComputeAddress::AppRunner(_)
                    ) {
                        return EnvValue::literal("443");
                    }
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

    if !common::is_non_network_key(key)
        && !value.contains("://")
        && let Some(addresses) = translate_address_list(ir, unit, value)
    {
        return addresses;
    }

    let mut out = EnvValue::default();
    let mut cursor = 0;
    for (url_start, url_end) in crate::topology::url_spans(value) {
        let Some(url) = crate::topology::parse_url(&value[url_start..url_end]) else {
            continue;
        };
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
            let address = compute_address(ir, unit, target);
            match address {
                ComputeAddress::Manual(_) => {}
                ComputeAddress::AppRunner(_) => {
                    let scheme = match url.scheme.to_ascii_lowercase().as_str() {
                        "http" | "https" => "https",
                        "ws" | "wss" => "wss",
                        _ => continue,
                    };
                    out.push_literal(&value[cursor..url_start]);
                    out.push_literal(scheme);
                    out.push_literal("://");
                    out.push_literal(&value[url_start + url.scheme.len() + 3..start]);
                    push_compute_address(&mut out, target, &address);
                    cursor = end;
                    if url.port.is_some()
                        && let Some(after) = value[end..].strip_prefix(':')
                    {
                        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                        cursor = end + 1 + digits;
                    }
                }
                _ => {
                    out.push_literal(&value[cursor..start]);
                    push_compute_address(&mut out, target, &address);
                    cursor = end;
                }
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

        if !value.contains("://") && !common::is_non_network_key(key) {
            for part in value.split([',', ';']) {
                if let Some((host, port)) = common::bare_host_port(part) {
                    if ir.datastores.iter().any(|d| d.name == host) {
                        add_target(host, None);
                    } else if let Some(target) = ir.compute.iter().find(|c| c.name == host) {
                        add_target(host, Some(mapped_compute_port(target, port)));
                    }
                }
            }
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
    for key in aws_secret_keys(ir, unit) {
        if let Some(Ok(resolved)) = resolve_connection(ir, unit, key) {
            add_target(&resolved.datastore.name, None);
        }
    }
    refs
}

pub(super) fn remaining_reference_warnings(ir: &ProjectIR) -> Vec<Diagnostic> {
    use crate::providers::references;

    let mut warnings = Vec::new();
    let specs = secret_specs(ir);
    for (unit_idx, unit) in ir.compute.iter().enumerate() {
        if unit.kind == ComputeKind::Stateful {
            continue;
        }
        for (key, value) in &unit.env {
            if is_file_secret(unit, key) {
                continue;
            }
            let secret = is_aws_secret(ir, unit, key, value);
            let generated_secret = secret
                && specs.iter().any(|spec| {
                    spec.unit_idx == unit_idx
                        && spec.env_name == effective_secret_name(unit, key)
                        && spec.var_name.is_none()
                });
            if generated_secret {
                continue;
            }
            // These connections already produce a manual requirement.
            if secret
                && ((is_fargate_target(unit)
                    && matches!(resolve_connection(ir, unit, key), Some(Err(_))))
                    || (!is_fargate_target(unit)
                        && (unit.secrets.contains(key) || has_managed_datastore_url(ir, value))))
            {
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
            let remaining_refs = references::extract(key, &remaining);
            let mut reported: Vec<String> = Vec::new();
            let mut add = |message: String, reported: &mut Vec<String>| {
                if !reported.contains(&message) {
                    reported.push(message.clone());
                    warnings.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Render,
                        message,
                    ));
                }
            };

            for reference in references::extract(key, value) {
                if common::is_loopback(reference.host) {
                    add(references::loopback_message(unit, key), &mut reported);
                    continue;
                }
                if let Some(name) = references::known(ir, unit, reference.host) {
                    let resolved = if secret {
                        false
                    } else {
                        aws_reference_resolved(
                            ir,
                            unit,
                            key,
                            &reference,
                            &remaining_refs,
                            &translated,
                        )
                    };
                    if resolved {
                        continue;
                    }
                    let reason = ir
                        .compute
                        .iter()
                        .find(|target| target.name == name)
                        .and_then(|target| match compute_address(ir, unit, target) {
                            ComputeAddress::Manual(reason) => Some(reason),
                            _ => None,
                        });
                    let message = if secret {
                        format!(
                            "{}: secret {} refers to Compose service {}; supply the deployed connection value",
                            quote(&unit.name),
                            quote(effective_secret_name(unit, key)),
                            quote(name)
                        )
                    } else if let Some(reason) = reason {
                        format!(
                            "{}: environment variable {} still refers to Compose service {}; {}; configure the deployed endpoint manually",
                            quote(&unit.name),
                            quote(key),
                            quote(name),
                            reason
                        )
                    } else {
                        format!(
                            "{}: environment variable {} still refers to Compose service {}; verify or replace this reference before applying",
                            quote(&unit.name),
                            quote(key),
                            quote(name)
                        )
                    };
                    add(message, &mut reported);
                } else if references::unknown_internal(ir, unit, &reference)
                    && references::report_unknown(key, &reference)
                {
                    add(
                        references::unknown_message(unit, key, secret, reference.host),
                        &mut reported,
                    );
                }
            }
        }

        if unit.target == Some(ComputeTarget::Apprunner) {
            for target in cyclic_apprunner_targets(ir) {
                let variable = format!("var.{}", apprunner_host_variable(target));
                let interpolation = format!("${{{variable}}}");
                let used = unit.env.iter().any(|(key, value)| {
                    (!is_aws_secret(ir, unit, key, value)
                        && translate_env(ir, unit, key, value)
                            .hcl()
                            .contains(&interpolation))
                        || (unit.secrets.contains(key)
                            && specs.iter().any(|spec| {
                                spec.unit_idx == unit_idx
                                    && spec.env_name == effective_secret_name(unit, key)
                                    && spec.value_expr.contains(&interpolation)
                            }))
                });
                if used {
                    warnings.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Render,
                        format!(
                            "{}: connection to App Runner service {} is part of a cycle; set {} to the destination hostname",
                            quote(&unit.name),
                            quote(&target.name),
                            variable
                        ),
                    ));
                }
            }
        }
    }
    warnings
}

fn aws_reference_resolved(
    ir: &ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    reference: &crate::providers::references::Reference<'_>,
    remaining: &[crate::providers::references::Reference<'_>],
    translated: &EnvValue,
) -> bool {
    use crate::providers::references::ReferenceKind;

    if let Some(target) = ir.compute.iter().find(|c| c.name == reference.host) {
        match compute_address(ir, unit, target) {
            ComputeAddress::Manual(_) => return false,
            ComputeAddress::Docker(_) => {
                return match reference.kind {
                    ReferenceKind::Url => true,
                    ReferenceKind::Host => {
                        host_prefix(key).is_some()
                            && unit
                                .env
                                .get(key)
                                .is_some_and(|value| value == reference.host)
                    }
                    ReferenceKind::HostPort => {
                        !common::is_non_network_key(key)
                            && unit
                                .env
                                .get(key)
                                .is_some_and(|value| !value.contains("://"))
                    }
                };
            }
            ComputeAddress::CloudMap | ComputeAddress::AppRunner(_) => {}
        }
    }
    let original = unit.env.get(key).map(String::as_str).unwrap_or("");
    translated != &EnvValue::literal(original)
        && !remaining.iter().any(|item| item.host == reference.host)
}
