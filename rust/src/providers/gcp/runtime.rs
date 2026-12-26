use super::*;
use crate::ir::Budget;
use crate::providers::connections as common;
use crate::topology::{ParsedUrl, parse_url, parse_urls, secret_file_base};

pub(super) fn production(ir: &ProjectIR) -> bool {
    ir.meta.budget == Budget::Production
}

pub(super) fn relational(d: &Datastore) -> bool {
    matches!(d.engine, DatastoreEngine::Postgres | DatastoreEngine::Mysql)
}

fn supported(d: &Datastore) -> bool {
    relational(d) || d.engine == DatastoreEngine::Redis
}

pub(super) fn hash(parts: &[&str]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for part in parts {
        for b in (part.len() as u64)
            .to_le_bytes()
            .into_iter()
            .chain(part.bytes())
        {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

pub(super) fn bounded(raw: &str, max: usize) -> String {
    let base = tf_name(raw);
    if base.len() <= max {
        return base;
    }
    let suffix = &hash(&[raw])[..8];
    let stem = base[..max - 9].trim_end_matches('-');
    format!("{stem}-{suffix}")
}

fn ident(raw: &str) -> String {
    tf_name(raw).replace('-', "_")
}

pub(super) fn cloud_name(unit: &ComputeUnit) -> String {
    let max = if is_job(unit) { 63 } else { 49 };
    bounded(&unit.name, max)
}

pub(super) fn datastore_name(d: &Datastore) -> String {
    if d.engine == DatastoreEngine::Redis {
        bounded(&d.name, 40)
    } else if relational(d) {
        bounded(&d.name, 98)
    } else {
        tf_name(&d.name)
    }
}

pub(super) fn is_continuous_worker(unit: &ComputeUnit) -> bool {
    unit.kind == ComputeKind::Worker && unit.execution == Some(crate::ir::ExecutionMode::Continuous)
}

pub(super) fn is_job(unit: &ComputeUnit) -> bool {
    matches!(unit.kind, ComputeKind::Worker | ComputeKind::Cron) && !is_continuous_worker(unit)
}

pub(super) fn rendered(unit: &ComputeUnit) -> bool {
    unit.kind != ComputeKind::Stateful
}

fn comment(value: &str) -> String {
    json_string(value)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[derive(Default, Clone)]
pub(super) struct Template {
    parts: Vec<(bool, String)>,
}

impl Template {
    fn lit(&mut self, value: &str) -> &mut Self {
        if let Some((false, last)) = self.parts.last_mut() {
            last.push_str(value);
        } else {
            self.parts.push((false, value.to_string()));
        }
        self
    }

    fn expr(&mut self, value: impl Into<String>) -> &mut Self {
        self.parts.push((true, value.into()));
        self
    }

    fn render(&self) -> String {
        if let [(true, value)] = self.parts.as_slice() {
            if value.ends_with(".port") {
                return format!("tostring({value})");
            }
            return value.clone();
        }
        let mut out = String::from("\"");
        for (expr, value) in &self.parts {
            if *expr {
                out.push_str("${");
                out.push_str(value);
                out.push('}');
            } else {
                let q = quote(value);
                out.push_str(&q[1..q.len() - 1]);
            }
        }
        out.push('"');
        out
    }
}

fn literal(value: &str) -> Template {
    let mut t = Template::default();
    t.lit(value);
    t
}

pub(crate) fn connection_states(
    ir: &ProjectIR,
) -> IndexMap<(String, String), (bool, Option<String>)> {
    let plan = Plan::new(ir);
    let mut result = IndexMap::new();
    for (name, unit) in &plan.units {
        for (key, binding) in &unit.env {
            let state = match binding {
                Binding::Plain(template) => {
                    let mut text = String::new();
                    for (expression, value) in &template.parts {
                        if *expression {
                            text.push('\0');
                        } else {
                            text.push_str(value);
                        }
                    }
                    (false, Some(text))
                }
                Binding::Secret(index) => {
                    let secret = &plan.secrets[*index];
                    (
                        secret.variable.is_some(),
                        secret.variable.is_none().then(|| secret.value.clone()),
                    )
                }
            };
            result.insert((name.clone(), key.clone()), state);
        }
    }
    result
}

fn expression(value: impl Into<String>) -> Template {
    let mut t = Template::default();
    t.expr(value);
    t
}

use crate::topology::url_spans;

use crate::providers::runtime::{image_registry as registry, is_local_registry as local_registry};

pub(super) fn needs_image(unit: &ComputeUnit) -> bool {
    match &unit.image {
        None => true,
        Some(image) => {
            local_registry(image) || (unit.build_context.is_some() && registry(image).is_none())
        }
    }
}

pub(super) fn image_digest(image: &str) -> Option<&str> {
    image.split_once('@').map(|(_, digest)| digest)
}

pub(super) fn served_port(unit: &ComputeUnit) -> u16 {
    crate::providers::runtime::internal_or_public_port(unit).unwrap_or(8080)
}

fn reserved_env(unit: &ComputeUnit, key: &str) -> bool {
    if is_continuous_worker(unit) {
        return false;
    }
    if is_job(unit) {
        matches!(
            key,
            "CLOUD_RUN_JOB"
                | "CLOUD_RUN_EXECUTION"
                | "CLOUD_RUN_TASK_INDEX"
                | "CLOUD_RUN_TASK_ATTEMPT"
                | "CLOUD_RUN_TASK_COUNT"
        )
    } else {
        matches!(key, "PORT" | "K_SERVICE" | "K_REVISION" | "K_CONFIGURATION")
    }
}

pub(super) fn is_public(unit: &ComputeUnit) -> bool {
    unit.kind == ComputeKind::Web
        && unit
            .ports
            .iter()
            .any(|p| p.public && p.protocol == Protocol::Tcp)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    Sql,
    Postgres,
    Mysql,
    Redis,
    Mongo,
}

impl Family {
    fn matches(self, d: &Datastore) -> bool {
        match self {
            Self::Sql => relational(d),
            Self::Postgres => d.engine == DatastoreEngine::Postgres,
            Self::Mysql => d.engine == DatastoreEngine::Mysql,
            Self::Redis => d.engine == DatastoreEngine::Redis,
            Self::Mongo => d.engine == DatastoreEngine::Mongodb,
        }
    }
}

fn scheme_family(scheme: &str) -> Option<Family> {
    match common::scheme_engine(scheme)? {
        DatastoreEngine::Postgres => Some(Family::Postgres),
        DatastoreEngine::Mysql => Some(Family::Mysql),
        DatastoreEngine::Redis => Some(Family::Redis),
        DatastoreEngine::Mongodb => Some(Family::Mongo),
        DatastoreEngine::Other => None,
    }
}

fn prefix_family(prefix: &str) -> Option<Family> {
    let p = prefix.to_ascii_uppercase();
    let last = p.rsplit('_').next().unwrap_or(&p);
    match last {
        "DB" | "DATABASE" | "SQL" => Some(Family::Sql),
        "POSTGRES" | "POSTGRESQL" | "PG" | "PGSQL" => Some(Family::Postgres),
        "MYSQL" | "MARIADB" => Some(Family::Mysql),
        "REDIS" | "CACHE" => Some(Family::Redis),
        "MONGO" | "MONGODB" => Some(Family::Mongo),
        _ => None,
    }
}

fn connection_prefix(key: &str) -> Option<&str> {
    let upper = key.to_ascii_uppercase();
    for suffix in ["_CONNECTION_STRING", "_URL", "_URI", "_DSN"] {
        if upper.ends_with(suffix) {
            return Some(&key[..key.len() - suffix.len()]);
        }
    }
    None
}

fn connection_family(key: &str) -> Option<Family> {
    let prefix = connection_prefix(key)?;
    let family = prefix_family(prefix)?;
    // CACHE_URL is only treated as Redis when the value or dependencies identify Redis.
    Some(family)
}

fn host_prefix(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    if upper == "PGHOSTADDR" {
        return Some("PG".to_string());
    }
    if upper.ends_with("_HOSTADDR") {
        return Some(key[..key.len() - "_HOSTADDR".len()].to_string());
    }
    common::host_prefix(key).map(str::to_string)
}

fn port_prefix(key: &str) -> Option<String> {
    common::port_prefix(key).map(str::to_string)
}

fn paired_host<'a>(unit: &'a ComputeUnit, prefix: &str) -> Option<(&'a String, &'a String)> {
    unit.env
        .iter()
        .find(|(key, _)| host_prefix(key).is_some_and(|p| p.eq_ignore_ascii_case(prefix)))
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(text) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(text, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_string())
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone, Debug)]
pub(super) struct Identity {
    pub username: String,
    pub database: String,
    pub default_user: bool,
    pub password_var: String,
}

impl Identity {
    pub fn password(&self) -> String {
        format!("var.{}", self.password_var)
    }
}

#[derive(Clone)]
pub(super) struct Secret {
    pub label: String,
    pub cloud_id: String,
    pub unit: String,
    pub value: String,
    pub variable: Option<String>,
}

#[derive(Clone)]
struct Mount {
    secret: usize,
    original: String,
    directory: String,
    file: String,
}

impl Mount {
    fn path(&self) -> String {
        format!("{}/{}", self.directory, self.file)
    }
}

#[derive(Clone)]
enum Binding {
    Plain(Template),
    Secret(usize),
}

#[derive(Clone, Default)]
pub(super) struct UnitPlan {
    env: IndexMap<String, Binding>,
    mounts: Vec<Mount>,
    datastores: IndexSet<String>,
    calls: IndexSet<String>,
}

pub(super) struct Plan<'a> {
    ir: &'a ProjectIR,
    pub units: IndexMap<String, UnitPlan>,
    secrets: Vec<Secret>,
    pub diagnostics: Vec<Diagnostic>,
    deferred: Vec<String>,
    used_vars: IndexSet<String>,
    pub identities: IndexMap<String, Identity>,
    databases: IndexMap<String, IndexSet<String>>,
    extra_vars: Vec<String>,
}

impl<'a> Plan<'a> {
    pub fn new(ir: &'a ProjectIR) -> Self {
        let mut used_vars: IndexSet<String> = ["project_name", "region", "vpc_cidr", "db_password"]
            .into_iter()
            .map(str::to_string)
            .collect();
        for d in ir.datastores.iter().filter(|d| relational(d)) {
            if let Some(name) = crate::credentials::password_var(ProviderId::Gcp, ir, d) {
                used_vars.insert(name);
            }
        }
        for unit in &ir.compute {
            if unit.kind != ComputeKind::Stateful && needs_image(unit) {
                let name = format!("{}_image", tf_name(&unit.name));
                used_vars.insert(name);
            }
        }
        let mut plan = Self {
            ir,
            units: IndexMap::new(),
            secrets: Vec::new(),
            diagnostics: Vec::new(),
            deferred: Vec::new(),
            used_vars,
            identities: IndexMap::new(),
            databases: IndexMap::new(),
            extra_vars: Vec::new(),
        };
        plan.validate_names();
        for d in ir.datastores.iter().filter(|d| relational(d)) {
            plan.plan_database(d);
        }
        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            plan.units.insert(unit.name.clone(), UnitPlan::default());
            plan.plan_unit(unit);
            plan.reference_diagnostics(unit);
        }
        plan.finish_mounts();
        plan
    }

    fn error(&mut self, message: String) {
        self.diagnostics
            .push(Diagnostic::error(DiagnosticStage::Render, message));
    }

    fn warn(&mut self, message: String) {
        if !self.diagnostics.iter().any(|d| d.message == message) {
            self.diagnostics
                .push(Diagnostic::warning(DiagnosticStage::Render, message));
        }
    }

    fn defer(&mut self, message: String) {
        self.warn(message.clone());
        let line = format!(
            "# TODO(dodeploy): {}",
            message
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
        );
        if !self.deferred.contains(&line) {
            self.deferred.push(line);
        }
    }

    fn unit_defer(&mut self, unit: &ComputeUnit, key: &str, reason: &str) {
        self.defer(format!(
            "service {} variable {}: {}",
            comment(&unit.name),
            comment(key),
            reason
        ));
    }

    fn allocate_var(&mut self, base: String) -> String {
        common::allocate_variable(&base, &mut self.used_vars)
    }

    fn validate_names(&mut self) {
        let ir = self.ir;
        let mut seen: IndexMap<(&str, String), &str> = IndexMap::new();
        let mut errors = Vec::new();
        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            let kind = if is_job(unit) {
                "Cloud Run job"
            } else if is_continuous_worker(unit) {
                "Cloud Run worker pool"
            } else {
                "Cloud Run service"
            };
            let name = cloud_name(unit);
            if let Some(previous) = seen.insert((kind, name.clone()), &unit.name) {
                errors.push(format!(
                    "{kind} names {} and {} both produce {}; rename one of them",
                    comment(previous),
                    comment(&unit.name),
                    comment(&name)
                ));
            }
        }
        for d in &ir.datastores {
            if !supported(d) {
                continue;
            }
            let kind = if d.engine == DatastoreEngine::Redis {
                "Memorystore instance"
            } else {
                "Cloud SQL instance"
            };
            let name = datastore_name(d);
            if let Some(previous) = seen.insert((kind, name.clone()), &d.name) {
                errors.push(format!(
                    "{kind} names {} and {} both produce {}; rename one of them",
                    comment(previous),
                    comment(&d.name),
                    comment(&name)
                ));
            }
        }
        for storage in ir
            .storage
            .iter()
            .filter(|s| matches!(s.kind, StorageKind::StaticAssets | StorageKind::Uploads))
        {
            let name = format!("{}-{}", tf_name(&ir.meta.name), tf_name(&storage.name));
            if name.len() > 63 || name.len() < 3 {
                errors.push(format!(
                    "storage {}: bucket name must contain 3 to 63 characters; shorten the project or storage name",
                    comment(&storage.name)
                ));
            }
        }
        for error in errors {
            self.error(error);
        }
    }

    fn plan_database(&mut self, d: &Datastore) {
        let ir = self.ir;
        let contract = ir.datastore_contracts.iter().find(|c| c.name == d.name);
        let mut username = contract.and_then(|c| c.username.clone());
        let mut database = contract.and_then(|c| c.database.clone());
        for unit in &ir.compute {
            for value in unit.env.values() {
                for url in parse_urls(value) {
                    if url.host == d.name && scheme_family(url.scheme).is_some_and(|f| f.matches(d))
                    {
                        if username.is_none() {
                            username = url.username.map(decode);
                        }
                        if database.is_none() {
                            database = url.database.map(decode);
                        }
                    }
                }
            }
        }
        let postgres = d.engine == DatastoreEngine::Postgres;
        let root = if postgres { "postgres" } else { "root" };
        let username = username.unwrap_or_else(|| {
            if production(ir) {
                "dodeploy".to_string()
            } else {
                root.to_string()
            }
        });
        let database = database.unwrap_or_else(|| {
            if postgres {
                "postgres".to_string()
            } else {
                "mysql".to_string()
            }
        });
        let mut databases = IndexSet::new();
        databases.insert(database.clone());
        for unit in &ir.compute {
            for value in unit.env.values() {
                for url in parse_urls(value) {
                    if url.host == d.name
                        && scheme_family(url.scheme).is_some_and(|f| f.matches(d))
                        && url.username.is_none_or(|u| decode(u) == username)
                        && let Some(db) = url.database
                    {
                        databases.insert(decode(db));
                    }
                }
            }
        }

        let user_limit = if postgres { 63 } else { 32 };
        let db_limit = if postgres { 63 } else { 64 };
        let valid = |s: &str, limit: usize| {
            !s.is_empty()
                && s.len() <= limit
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        };
        let lower = username.to_ascii_lowercase();
        let reserved = if postgres {
            lower.starts_with("pg_")
                || matches!(
                    lower.as_str(),
                    "cloudsqladmin"
                        | "cloudsqlagent"
                        | "cloudsqlconnpooladmin"
                        | "cloudsqlimportexport"
                        | "cloudsqllogical"
                        | "cloudsqlobservability"
                        | "cloudsqlreplica"
                        | "cloudsqlsuperuser"
                )
        } else {
            lower.starts_with("cloudsql")
                || matches!(
                    lower.as_str(),
                    "mysql.sys" | "mysql.session" | "mysql.infoschema"
                )
        };
        if !valid(&username, user_limit) || reserved {
            self.error(format!(
                "datastore {}: invalid or reserved Cloud SQL username {}; use 1 to {user_limit} letters, digits, underscores or hyphens",
                comment(&d.name),
                comment(&username)
            ));
        }
        for db in &databases {
            let reserved_db = if postgres {
                matches!(db.as_str(), "template0" | "template1" | "cloudsqladmin")
            } else {
                matches!(
                    db.to_ascii_lowercase().as_str(),
                    "information_schema" | "performance_schema" | "sys"
                )
            };
            if !valid(db, db_limit) || reserved_db {
                self.error(format!(
                    "datastore {}: invalid or reserved Cloud SQL database name {}; use 1 to {db_limit} letters, digits, underscores or hyphens",
                    comment(&d.name),
                    comment(db)
                ));
            }
        }
        let default_user = username == root;
        let password_var = if production(ir) && !default_user {
            let name = self.allocate_var(format!(
                "db_{}_{}_password",
                ident(&d.name),
                &hash(&[&d.name])[..8]
            ));
            self.extra_vars.push(password_variable(
                &name,
                &format!("Password for application user of database {}", d.name),
                true,
            ));
            name
        } else {
            crate::credentials::password_var(ProviderId::Gcp, ir, d)
                .unwrap_or_else(|| "db_password".to_string())
        };
        if production(ir) && default_user {
            self.warn(format!(
                "datastore {}: application uses the default database administrator; configure a separate database user to limit privileges",
                comment(&d.name)
            ));
        }
        self.databases.insert(d.name.clone(), databases);
        self.identities.insert(
            d.name.clone(),
            Identity {
                username,
                database,
                default_user,
                password_var,
            },
        );
    }
}

pub(super) fn password_variable(name: &str, description: &str, production: bool) -> String {
    let condition = if production {
        format!("try(length(var.{name}) >= 12 && length(var.{name}) <= 128, false)")
    } else {
        format!("try(length(var.{name}) > 0 && length(var.{name}) <= 128, false)")
    };
    let message = if production {
        "Database password must contain 12 to 128 characters."
    } else {
        "Database password must contain 1 to 128 characters."
    };
    format!(
        "variable \"{name}\" {{\n  type        = string\n  sensitive   = true\n  nullable    = false\n  description = {}\n  validation {{\n    condition     = {condition}\n    error_message = {}\n  }}\n}}\n",
        quote(description),
        quote(message)
    )
}

impl<'a> Plan<'a> {
    fn datastore(&self, name: &str) -> Option<&'a Datastore> {
        self.ir.datastores.iter().find(|d| d.name == name)
    }

    fn service(&self, name: &str) -> Option<&'a ComputeUnit> {
        self.ir.compute.iter().find(|u| u.name == name)
    }

    fn infer(
        &self,
        unit: &ComputeUnit,
        key: &str,
        family: Family,
        file: Option<&str>,
    ) -> Result<&'a Datastore, String> {
        let prefix = connection_prefix(key)
            .map(str::to_string)
            .or_else(|| port_prefix(key))
            .or_else(|| host_prefix(key))
            .unwrap_or_default();
        if let Some((_, host)) = paired_host(unit, &prefix)
            && !host.trim().is_empty()
        {
            return match self.datastore(host.trim()) {
                Some(d) if family.matches(d) && supported(d) => Ok(d),
                _ => Err("the corresponding host variable does not identify a compatible managed datastore".to_string()),
            };
        }
        if let Some(file) = file {
            let name = file.rsplit('/').next().unwrap_or(file);
            if let Some(d) = self.datastore(name)
                && family.matches(d)
                && supported(d)
            {
                return Ok(d);
            }
        }
        let dependencies = common::dependent_datastores(self.ir, unit, |d| family.matches(d));
        match dependencies.as_slice() {
            [d] if supported(d) => Ok(*d),
            [_] => Err("the selected datastore is not supported on GCP".to_string()),
            [] => {
                Err("no matching datastore dependency identifies the connection target".to_string())
            }
            _ => Err("multiple datastore dependencies match this connection".to_string()),
        }
    }

    fn resolve_connection(
        &self,
        unit: &ComputeUnit,
        key: &str,
        value: Option<&str>,
        file: Option<&str>,
    ) -> Result<(&'a Datastore, Template), String> {
        let value = value.map(str::trim).filter(|v| !v.is_empty());
        let (d, url) = if let Some(value) = value {
            let urls = parse_urls(value);
            if urls.len() != 1 || !value.starts_with(urls[0].scheme) {
                return Err(
                    "the connection value does not identify a single managed datastore".to_string(),
                );
            }
            let url = common::single_url(value)
                .ok_or_else(|| "the connection value contains additional content".to_string())?;
            let family = scheme_family(url.scheme).ok_or_else(|| {
                "the connection value is not a supported database URL".to_string()
            })?;
            if let Some(expected) = connection_family(key)
                && expected != Family::Sql
                && expected != family
                && !(expected == Family::Redis && key.to_ascii_uppercase().contains("CACHE"))
            {
                return Err("the connection URL protocol does not match the variable".to_string());
            }
            let d = self.datastore(url.host).ok_or_else(|| {
                "the connection points to an external or unknown host".to_string()
            })?;
            if !family.matches(d) || !supported(d) {
                return Err(
                    "the connection target is not a compatible managed GCP datastore".to_string(),
                );
            }
            (d, Some(url))
        } else {
            let family = connection_family(key)
                .ok_or_else(|| "the connection type is unknown".to_string())?;
            (self.infer(unit, key, family, file)?, None)
        };
        let dsn = self.dsn(d, url.as_ref())?;
        Ok((d, dsn))
    }

    fn dsn(&self, d: &Datastore, url: Option<&ParsedUrl<'_>>) -> Result<Template, String> {
        let label = tf_name(&d.name);
        let mut t = Template::default();
        let mut query = String::new();
        if d.engine == DatastoreEngine::Redis {
            let db = url.and_then(|u| u.database).unwrap_or("0");
            if db.parse::<u16>().is_err()
                || url.is_some_and(|u| u.path.split('/').filter(|s| !s.is_empty()).count() > 1)
            {
                return Err("the Redis URL must use a numeric database index".to_string());
            }
            if url.is_some_and(|u| u.username.is_some_and(|name| name != "default")) {
                return Err(
                    "Memorystore does not support the Redis username in this URL".to_string(),
                );
            }
            if production(self.ir) {
                t.lit("rediss://:")
                    .expr(format!(
                        "urlencode(google_redis_instance.{label}.auth_string)"
                    ))
                    .lit("@");
            } else {
                if url.is_some_and(|u| u.scheme.eq_ignore_ascii_case("rediss")) {
                    return Err(
                        "the requested Redis TLS connection requires --budget production"
                            .to_string(),
                    );
                }
                t.lit("redis://");
            }
            t.expr(format!("google_redis_instance.{label}.host"))
                .lit(":")
                .expr(format!("google_redis_instance.{label}.port"))
                .lit("/")
                .lit(db);
        } else {
            let identity = self
                .identities
                .get(&d.name)
                .ok_or_else(|| "the datastore is not supported on GCP".to_string())?;
            if let Some(url) = url {
                if url.username.is_some_and(|u| decode(u) != identity.username) {
                    return Err(
                        "the connection URL specifies a different database user".to_string()
                    );
                }
                if url.path.split('/').filter(|s| !s.is_empty()).count() > 1 {
                    return Err(
                        "the connection URL contains an unsupported database path".to_string()
                    );
                }
            }
            let database = url
                .and_then(|u| u.database)
                .map(decode)
                .unwrap_or_else(|| identity.database.clone());
            let postgres = d.engine == DatastoreEngine::Postgres;
            t.lit(if postgres { "postgres://" } else { "mysql://" })
                .lit(&encode(&identity.username))
                .lit(":")
                .expr(format!("urlencode({})", identity.password()))
                .lit("@")
                .expr(format!(
                    "google_sql_database_instance.{label}.private_ip_address"
                ))
                .lit(if postgres { ":5432/" } else { ":3306/" })
                .lit(&encode(&database));
            if postgres && production(self.ir) {
                query = "sslmode=require".to_string();
            }
        }
        if !query.is_empty() {
            t.lit("?").lit(&query);
        }
        Ok(t)
    }

    fn connection_with_options(
        &self,
        unit: &ComputeUnit,
        key: &str,
        value: Option<&str>,
        file: Option<&str>,
    ) -> Result<(&'a Datastore, Template), String> {
        let (d, mut t) = self.resolve_connection(unit, key, value, file)?;
        let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
            return Ok((d, t));
        };
        let (without_fragment, fragment) = match value.split_once('#') {
            Some((a, b)) => (a, Some(b)),
            None => (value, None),
        };
        if fragment.is_some() {
            return Err("the connection URL contains an unsupported fragment".to_string());
        }
        let Some((_, query)) = without_fragment.split_once('?') else {
            return Ok((d, t));
        };
        let mut kept = Vec::new();
        let mut has_ssl = false;
        for param in query.split('&').filter(|p| !p.is_empty()) {
            let (name, val) = param.split_once('=').unwrap_or((param, ""));
            let lower = decode(name).to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "host"
                    | "hostaddr"
                    | "port"
                    | "dbname"
                    | "database"
                    | "user"
                    | "password"
                    | "passwd"
                    | "sslpassword"
                    | "service"
            ) {
                return Err(
                    "the connection URL overrides connection settings in its query parameters"
                        .to_string(),
                );
            }
            if d.engine == DatastoreEngine::Postgres && lower == "sslmode" {
                has_ssl = true;
                if production(self.ir) && !matches!(val, "require" | "verify-ca" | "verify-full") {
                    return Err(
                        "production database connections require TLS; update the URL sslmode"
                            .to_string(),
                    );
                }
            }
            kept.push(param);
        }
        if d.engine == DatastoreEngine::Postgres && production(self.ir) && !has_ssl {
            kept.push("sslmode=require");
        }
        // Remove the default query appended by dsn before adding the original options.
        if let Some((false, last)) = t.parts.last_mut()
            && last.ends_with("?sslmode=require")
        {
            last.truncate(last.len() - "?sslmode=require".len());
        }
        if !kept.is_empty() {
            t.lit("?").lit(&kept.join("&"));
        }
        Ok((d, t))
    }

    fn add_secret(&mut self, unit: &ComputeUnit, key: &str, value: Option<String>) -> usize {
        let h = hash(&[&unit.name, key]);
        let label = format!(
            "secret-{}-{}",
            bounded(&format!("{}-{}", unit.name, key), 40),
            &h[..12]
        );
        let cloud_id = format!(
            "{}-{}",
            bounded(&format!("{}-{}-{}", self.ir.meta.name, unit.name, key), 180),
            h
        );
        let (value, variable) = match value {
            Some(value) => (value, None),
            None => {
                let name = self.allocate_var(format!(
                    "{}_{}_{}_secret",
                    ident(&bounded(&unit.name, 30)),
                    ident(&bounded(key, 30)),
                    &h[..12]
                ));
                (format!("var.{name}"), Some(name))
            }
        };
        self.secrets.push(Secret {
            label,
            cloud_id,
            unit: unit.name.clone(),
            value,
            variable,
        });
        self.secrets.len() - 1
    }

    fn use_datastore(&mut self, unit: &ComputeUnit, d: &Datastore) {
        self.units
            .get_mut(&unit.name)
            .unwrap()
            .datastores
            .insert(d.name.clone());
    }

    fn service_host(&self, target: &ComputeUnit) -> Template {
        let mut t = Template::default();
        t.lit(&cloud_name(target))
            .lit("-")
            .expr("data.google_project.dodeploy.number")
            .lit(".")
            .expr("var.region")
            .lit(".run.app");
        t
    }

    fn append(&self, out: &mut Template, other: Template) {
        out.parts.extend(other.parts);
    }

    fn rewrite(&mut self, unit: &ComputeUnit, key: &str, value: &str) -> Template {
        let mut out = Template::default();
        let mut last = 0;
        for (start, end) in url_spans(value) {
            out.lit(&value[last..start]);
            let raw = &value[start..end];
            last = end;
            let Some(url) = parse_url(raw) else {
                out.lit(raw);
                continue;
            };
            if self.datastore(url.host).is_some() {
                if scheme_family(url.scheme).is_some() {
                    match self.connection_with_options(unit, "", Some(raw), None) {
                        Ok((d, t)) => {
                            self.use_datastore(unit, d);
                            self.append(&mut out, t);
                        }
                        Err(reason) => {
                            self.unit_defer(unit, key, &reason);
                            out.lit(raw);
                        }
                    }
                } else {
                    self.unit_defer(
                        unit,
                        key,
                        "unsupported protocol for a managed datastore; configure the endpoint manually",
                    );
                    out.lit(raw);
                }
                continue;
            }
            let Some(target) = self.service(url.host) else {
                out.lit(raw);
                continue;
            };
            if target.kind != ComputeKind::Web {
                self.unit_defer(
                    unit,
                    key,
                    "the referenced service has no Cloud Run HTTP endpoint; configure this connection manually",
                );
                out.lit(raw);
                continue;
            }
            let scheme = match url.scheme.to_ascii_lowercase().as_str() {
                "http" | "https" => "https",
                "ws" | "wss" => "wss",
                _ => {
                    self.unit_defer(
                        unit,
                        key,
                        "Cloud Run service discovery supports HTTP, HTTPS, WebSocket and secure WebSocket URLs; configure this protocol manually",
                    );
                    out.lit(raw);
                    continue;
                }
            };
            let target_port = served_port(target);
            if url.port.is_some_and(|port| port != target_port) {
                self.unit_defer(
                    unit,
                    key,
                    &format!(
                        "the URL targets a different port; Cloud Run forwards HTTPS traffic to container port {target_port}"
                    ),
                );
            }
            let rest = &raw[url.scheme.len() + 3..];
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let suffix = &rest[authority_end..];
            out.lit(scheme).lit("://");
            let host = self.service_host(target);
            self.append(&mut out, host);
            out.lit(suffix);
            if target.name != unit.name {
                self.units
                    .get_mut(&unit.name)
                    .unwrap()
                    .calls
                    .insert(target.name.clone());
            }
        }
        out.lit(&value[last..]);
        out
    }
}

fn has_credentials(value: &str) -> bool {
    url_spans(value).iter().any(|(start, end)| {
        let raw = &value[*start..*end];
        let Some((_, rest)) = raw.split_once("://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        authority.contains('@')
    })
}

use crate::providers::runtime::valid_secret_file_path as valid_file_path;

pub(super) fn mounts_file_secret(unit: &ComputeUnit, path: &str) -> bool {
    rendered(unit) && valid_file_path(path.trim())
}

impl<'a> Plan<'a> {
    fn secret_content(
        &mut self,
        unit: &ComputeUnit,
        key: &str,
        value: Option<&str>,
        file: Option<&str>,
    ) -> Option<String> {
        let urls = value.map(parse_urls).unwrap_or_default();
        let datastore_url = urls.iter().any(|u| scheme_family(u.scheme).is_some());
        let connection = connection_family(key).is_some();

        // A cache URL can refer to an HTTP cache service; let normal URL rewriting handle it.
        let cache_http = connection_family(key) == Some(Family::Redis)
            && key.to_ascii_uppercase().contains("CACHE")
            && urls
                .first()
                .is_some_and(|u| matches!(u.scheme, "http" | "https"));

        if (datastore_url || connection) && !cache_http {
            if urls.len() == 1 || !datastore_url {
                match self.connection_with_options(unit, key, value, file) {
                    Ok((d, t)) => {
                        self.use_datastore(unit, d);
                        return Some(t.render());
                    }
                    Err(reason) => {
                        self.unit_defer(
                            unit,
                            key,
                            &format!(
                                "{reason}; supply the intended connection through the generated sensitive Terraform variable"
                            ),
                        );
                        return None;
                    }
                }
            }
            self.unit_defer(
                unit,
                key,
                "multiple database URLs cannot be resolved as one connection; supply the intended value through the generated sensitive Terraform variable",
            );
            return None;
        }

        let password_prefix = match key.to_ascii_uppercase().as_str() {
            "PGPASSWORD" => Some("PG".to_string()),
            upper => upper
                .strip_suffix("_PASSWORD")
                .or_else(|| upper.strip_suffix("_PASS"))
                .map(str::to_string),
        };
        if let Some(prefix) = password_prefix
            && let Some(family) = prefix_family(&prefix)
            && family != Family::Mongo
        {
            let lookup = format!("{prefix}_URL");
            let mut resolved = None;
            // Prefer an explicit connection URL with the same prefix.
            let explicit = unit.env.iter().find(|(other, v)| {
                connection_prefix(other).is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
                    && !v.trim().is_empty()
            });
            if let Some((other, v)) = explicit {
                if let Ok((d, _)) = self.connection_with_options(unit, other, Some(v), None) {
                    resolved = Some(d);
                }
            } else if let Ok(d) = self.infer(unit, &lookup, family, file) {
                resolved = Some(d);
            }
            if let Some(d) = resolved {
                let value = if d.engine == DatastoreEngine::Redis {
                    if production(self.ir) {
                        Some(format!(
                            "google_redis_instance.{}.auth_string",
                            tf_name(&d.name)
                        ))
                    } else {
                        None
                    }
                } else {
                    self.identities.get(&d.name).map(Identity::password)
                };
                if let Some(value) = value {
                    self.use_datastore(unit, d);
                    return Some(value);
                }
            }
        }

        if let Some(value) = value {
            if has_credentials(value) {
                self.unit_defer(
                    unit,
                    key,
                    "supply this credential through the generated sensitive Terraform variable",
                );
                return None;
            }
            // Non-secret-looking URLs are classified as secrets by the shared Compose
            // heuristic. Rewrite known service URLs without requiring another input.
            let service_url =
                !urls.is_empty() && urls.iter().all(|u| self.service(u.host).is_some());
            if service_url && file.is_none() {
                let rewritten = self.rewrite(unit, key, value);
                return Some(rewritten.render());
            }
        }
        None
    }

    fn endpoint_for_host(
        &mut self,
        unit: &ComputeUnit,
        key: &str,
        host: &str,
    ) -> Option<(Template, Template)> {
        if let Some(d) = self.datastore(host) {
            if !supported(d) {
                self.unit_defer(
                    unit,
                    key,
                    "the referenced datastore is not supported on GCP; configure the endpoint manually",
                );
                return None;
            }
            self.use_datastore(unit, d);
            let label = tf_name(&d.name);
            return Some(if d.engine == DatastoreEngine::Redis {
                (
                    expression(format!("google_redis_instance.{label}.host")),
                    expression(format!("google_redis_instance.{label}.port")),
                )
            } else {
                (
                    expression(format!(
                        "google_sql_database_instance.{label}.private_ip_address"
                    )),
                    literal(if d.engine == DatastoreEngine::Postgres {
                        "5432"
                    } else {
                        "3306"
                    }),
                )
            });
        }
        if let Some(target) = self.service(host) {
            if target.kind != ComputeKind::Web {
                self.unit_defer(
                    unit,
                    key,
                    "the referenced service has no Cloud Run HTTP endpoint; configure this connection manually",
                );
                return None;
            }
            if target.name != unit.name {
                self.units
                    .get_mut(&unit.name)
                    .unwrap()
                    .calls
                    .insert(target.name.clone());
            }
            return Some((self.service_host(target), literal("443")));
        }
        None
    }

    fn host_for_port(&mut self, unit: &ComputeUnit, key: &str) -> Option<String> {
        let prefix = port_prefix(key)?;
        // PORT is the listening port of the current service.
        if prefix.is_empty() {
            return None;
        }
        if let Some((_, host)) = paired_host(unit, &prefix) {
            if host.trim().is_empty() {
                let family = prefix_family(&prefix)?;
                return self.infer_host(unit, key, family);
            }
            return Some(host.trim().to_string());
        }
        if prefix.is_empty() {
            return None;
        }
        for (other, value) in &unit.env {
            if connection_prefix(other).is_some_and(|p| p.eq_ignore_ascii_case(&prefix)) {
                let urls = parse_urls(value);
                if urls.len() == 1 {
                    return Some(urls[0].host.to_string());
                }
                if !value.trim().is_empty() {
                    return None;
                }
            }
        }
        let family = prefix_family(&prefix)?;
        self.infer_host(unit, key, family)
    }

    fn infer_host(&mut self, unit: &ComputeUnit, key: &str, family: Family) -> Option<String> {
        match self.infer(unit, key, family, None) {
            Ok(d) => Some(d.name.clone()),
            Err(reason) => {
                // Only flag missing inference when the project actually contains
                // a compatible datastore or the unit declares such a dependency.
                if self.ir.datastores.iter().any(|d| family.matches(d)) {
                    self.unit_defer(
                        unit,
                        key,
                        &format!("{reason}; set this variable to the intended endpoint"),
                    );
                }
                None
            }
        }
    }

    fn plain_value(&mut self, unit: &ComputeUnit, key: &str, value: &str) -> Template {
        if let Some(prefix) = host_prefix(key) {
            let host = value.trim();
            if host.is_empty() {
                if let Some(family) = prefix_family(&prefix)
                    && let Some(inferred) = self.infer_host(unit, key, family)
                    && let Some((endpoint, _)) = self.endpoint_for_host(unit, key, &inferred)
                {
                    return endpoint;
                }
                return literal(value);
            }
            if let Some((endpoint, _)) = self.endpoint_for_host(unit, key, host) {
                return endpoint;
            }
            // Accept host:port values in conventional host variables.
            if let Some((name, port)) = host.rsplit_once(':')
                && port.parse::<u16>().is_ok()
                && (self.datastore(name).is_some() || self.service(name).is_some())
            {
                if let Some(target) = self.service(name)
                    && port.parse::<u16>().ok() != Some(served_port(target))
                {
                    self.unit_defer(
                        unit,
                        key,
                        "the host refers to a different port than the Cloud Run container port",
                    );
                }
                if let Some((mut endpoint, target_port)) = self.endpoint_for_host(unit, key, name) {
                    endpoint.lit(":");
                    self.append(&mut endpoint, target_port);
                    return endpoint;
                }
            }
            if !value.contains("://") {
                return literal(value);
            }
        }

        if port_prefix(key).is_some()
            && let Some(host) = self.host_for_port(unit, key)
        {
            if let Some(target) = self.service(&host)
                && target.kind == ComputeKind::Web
                && let Ok(port) = value.parse::<u16>()
                && port != served_port(target)
                && port != 443
            {
                self.unit_defer(
                    unit,
                    key,
                    "the port differs from the target Cloud Run container port; Cloud Run serves this service over HTTPS on port 443",
                );
            }
            if let Some((_, port)) = self.endpoint_for_host(unit, key, &host) {
                return port;
            }
        }

        if !common::is_non_network_key(key) && !value.contains("://") {
            let mut out = Template::default();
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
                if let Some((name, port)) = common::bare_host_port(trimmed)
                    && name != unit.name
                    && (self.datastore(name).is_some() || self.service(name).is_some())
                {
                    if let Some(target) = self.service(name)
                        && target.kind == ComputeKind::Web
                        && port != served_port(target)
                    {
                        self.unit_defer(
                            unit,
                            key,
                            "the host refers to a different port than the Cloud Run container port",
                        );
                    }
                    if let Some((endpoint, target_port)) = self.endpoint_for_host(unit, key, name) {
                        let leading = &part[..part.len() - part.trim_start().len()];
                        let trailing = &part[part.trim_end().len()..];
                        out.lit(leading);
                        self.append(&mut out, endpoint);
                        out.lit(":");
                        self.append(&mut out, target_port);
                        out.lit(trailing);
                        replaced = true;
                        changed = true;
                    }
                }
                if !replaced {
                    out.lit(part);
                }
                if index < value.len() {
                    out.lit(&ch.to_string());
                }
                start = index + ch.len_utf8();
            }
            if changed {
                return out;
            }
        }

        self.rewrite(unit, key, value)
    }

    fn reference_diagnostics(&mut self, unit: &ComputeUnit) {
        use crate::providers::references::{self, Rendered};

        for (key, value) in &unit.env {
            if common::is_file_secret(unit, key) {
                continue;
            }
            let Some(binding) = self.units[&unit.name].env.get(key) else {
                continue;
            };
            let (secret, rendered) = match binding {
                Binding::Plain(template) => {
                    let mut text = String::new();
                    for (expr, part) in &template.parts {
                        if *expr {
                            text.push('\0');
                        } else {
                            text.push_str(part);
                        }
                    }
                    (false, Rendered::Text(text))
                }
                Binding::Secret(index) => {
                    let secret = &self.secrets[*index];
                    let rendered = if secret.variable.is_some() {
                        Rendered::Manual
                    } else {
                        references::hcl_text(&secret.value)
                            .map(Rendered::Text)
                            .unwrap_or(Rendered::Generated)
                    };
                    (true, rendered)
                }
            };
            let prefix = format!("service {} variable {}:", comment(&unit.name), comment(key));
            let already_deferred = self.deferred.iter().any(|line| line.contains(&prefix));
            for message in references::issues(self.ir, unit, key, value, secret, &rendered) {
                // Preserve the more specific diagnostic already emitted for this variable.
                if already_deferred && !message.contains("loopback address") {
                    continue;
                }
                if already_deferred && matches!(rendered, Rendered::Manual) {
                    continue;
                }
                self.defer(message);
            }
        }
    }

    fn plan_unit(&mut self, unit: &ComputeUnit) {
        for dep in &unit.depends_on {
            if let Some(d) = self.datastore(dep)
                && supported(d)
            {
                self.use_datastore(unit, d);
            }
            if let Some(target) = self.service(dep)
                && target.kind == ComputeKind::Web
                && target.name != unit.name
                && !is_public(target)
            {
                self.units
                    .get_mut(&unit.name)
                    .unwrap()
                    .calls
                    .insert(target.name.clone());
            }
        }

        let mut keys: Vec<String> = unit.env.keys().cloned().collect();
        for key in &unit.secrets {
            if !keys.contains(key) {
                keys.push(key.clone());
            }
        }

        for key in keys {
            let value = unit.env.get(&key).map(String::as_str);
            if common::is_file_secret(unit, &key) {
                let base = common::effective_secret_name(unit, &key);
                let path = value.unwrap().trim();
                let content = self.secret_content(unit, base, None, Some(path));
                if valid_file_path(path) {
                    let existing = self.units[&unit.name]
                        .mounts
                        .iter()
                        .find(|m| m.original == path)
                        .cloned();
                    if let Some(existing) = existing {
                        let previous = &self.secrets[existing.secret];
                        let same = match (&content, &previous.variable) {
                            (Some(content), None) => content == &previous.value,
                            _ => false,
                        };
                        if !same {
                            self.error(format!(
                                "service {}: multiple variables assign different secrets to file {}; use separate files",
                                comment(&unit.name),
                                comment(path)
                            ));
                        }
                    } else {
                        let secret = self.add_secret(unit, &key, content);
                        let (directory, file) = path.rsplit_once('/').unwrap();
                        self.units.get_mut(&unit.name).unwrap().mounts.push(Mount {
                            secret,
                            original: path.to_string(),
                            directory: directory.to_string(),
                            file: file.to_string(),
                        });
                    }
                    self.units
                        .get_mut(&unit.name)
                        .unwrap()
                        .env
                        .insert(key.clone(), Binding::Plain(literal(path)));
                } else {
                    let conflict =
                        unit.env.contains_key(base) || unit.secrets.iter().any(|s| s == base);
                    if conflict {
                        self.error(format!(
                            "service {}: {} and {} define conflicting secret values",
                            comment(&unit.name),
                            comment(&key),
                            comment(base)
                        ));
                        continue;
                    }
                    self.unit_defer(
                        unit,
                        &key,
                        &format!(
                            "secret file cannot be mounted; translated to environment variable {}; confirm the application reads this variable",
                            comment(base)
                        ),
                    );
                    let secret = self.add_secret(unit, &key, content);
                    self.units
                        .get_mut(&unit.name)
                        .unwrap()
                        .env
                        .insert(base.to_string(), Binding::Secret(secret));
                }
                continue;
            }

            let secret = unit.secrets.contains(&key)
                || value.is_some_and(has_credentials)
                || value.is_some_and(|v| {
                    parse_urls(v)
                        .iter()
                        .any(|u| scheme_family(u.scheme).is_some())
                })
                || connection_family(&key).is_some_and(|f| {
                    f != Family::Redis
                        || !key.to_ascii_uppercase().contains("CACHE")
                        || self
                            .ir
                            .datastores
                            .iter()
                            .any(|d| d.engine == DatastoreEngine::Redis)
                });

            let binding = if secret {
                let content = self.secret_content(unit, &key, value, None);
                Binding::Secret(self.add_secret(unit, &key, content))
            } else {
                Binding::Plain(self.plain_value(unit, &key, value.unwrap_or("")))
            };
            if self.units[&unit.name].env.contains_key(&key) {
                self.error(format!(
                    "service {}: duplicate environment variable {}",
                    comment(&unit.name),
                    comment(&key)
                ));
                continue;
            }
            self.units
                .get_mut(&unit.name)
                .unwrap()
                .env
                .insert(key, binding);
        }

        for mount in &unit.secret_mounts {
            if self.units[&unit.name]
                .mounts
                .iter()
                .any(|existing| existing.original == mount.target)
            {
                self.error(format!(
                    "service {}: multiple secrets are assigned to file {}; use separate files",
                    comment(&unit.name),
                    comment(&mount.target)
                ));
                continue;
            }
            let key = format!("__compose_secret_{}", mount.target);
            let secret = self.add_secret(unit, &key, None);
            let (directory, file) = mount.target.rsplit_once('/').unwrap_or(("", ""));
            self.units.get_mut(&unit.name).unwrap().mounts.push(Mount {
                secret,
                original: mount.target.clone(),
                directory: directory.to_string(),
                file: file.to_string(),
            });
        }

        let reserved: Vec<String> = self.units[&unit.name]
            .env
            .keys()
            .filter(|key| reserved_env(unit, key))
            .cloned()
            .collect();
        for key in reserved {
            let matching_port = key == "PORT"
                && !unit.secrets.contains(&key)
                && unit
                    .env
                    .get(&key)
                    .and_then(|v| v.trim().parse::<u16>().ok())
                    == Some(served_port(unit));
            if !matching_port {
                self.unit_defer(
                    unit,
                    &key,
                    "Cloud Run sets this reserved environment variable automatically; remove the conflicting setting or align PORT with the container port",
                );
            }
        }

        if production(self.ir) {
            let caches: Vec<String> = self.units[&unit.name]
                .datastores
                .iter()
                .filter(|name| {
                    self.datastore(name)
                        .is_some_and(|d| d.engine == DatastoreEngine::Redis)
                })
                .cloned()
                .collect();
            for cache in caches {
                let label = tf_name(&cache);
                let ca_key = format!("__redis_ca_{cache}");
                let value = format!(
                    "join(\"\\n\", [for cert in google_redis_instance.{label}.server_ca_certs : cert.cert])"
                );
                let secret = self.add_secret(unit, &ca_key, Some(value));
                let directory = format!("/run/dodeploy-ca/{}", bounded(&cache, 40));
                self.units.get_mut(&unit.name).unwrap().mounts.push(Mount {
                    secret,
                    original: format!("{directory}/ca.pem"),
                    directory,
                    file: "ca.pem".to_string(),
                });
                let cache_id = ident(&cache).to_ascii_uppercase();
                let base = if cache_id == "REDIS" {
                    "REDIS_CA_CERT_FILE".to_string()
                } else {
                    format!("REDIS_{cache_id}_CA_CERT_FILE")
                };
                let mut env_name = base.clone();
                let mut n = 2;
                while self.units[&unit.name].env.contains_key(&env_name) {
                    env_name = format!("{base}_{n}");
                    n += 1;
                }
                let path = self.units[&unit.name].mounts.last().unwrap().path();
                self.units
                    .get_mut(&unit.name)
                    .unwrap()
                    .env
                    .insert(env_name.clone(), Binding::Plain(literal(&path)));
                self.defer(format!(
                    "service {}: configure the Redis client for {} to trust the CA certificate at {}; the path is provided in {}",
                    comment(&unit.name),
                    comment(&cache),
                    comment(&path),
                    comment(&env_name)
                ));
            }
        }
    }

    fn finish_mounts(&mut self) {
        let ir = self.ir;
        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            let mounts = &mut self.units.get_mut(&unit.name).unwrap().mounts;
            let directories: Vec<String> = mounts.iter().map(|m| m.directory.clone()).collect();
            let arguments: Vec<&String> = unit
                .command
                .iter()
                .flatten()
                .chain(unit.entrypoint.iter().flatten())
                .chain(unit.healthcheck.iter().flat_map(|h| h.command.iter()))
                .collect();
            // Keep as many original paths as Cloud Run permits. Prefer files
            // named directly by the application's commands.
            let mut order: Vec<usize> = (0..mounts.len()).collect();
            order.sort_by_key(|&i| {
                let original = &mounts[i].original;
                let user_file = unit.env.iter().any(|(key, value)| {
                    secret_file_base(key, value).is_some() && value.trim() == original
                });
                let referenced = arguments.iter().any(|arg| arg.contains(original));
                (!user_file, !referenced)
            });
            let overlaps = |a: &str, b: &str| {
                a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
            };
            let mut retained: Vec<usize> = Vec::new();
            for i in order {
                if retained
                    .iter()
                    .all(|&j| !overlaps(&directories[i], &directories[j]))
                {
                    retained.push(i);
                }
            }
            let mut relocated = IndexMap::new();
            for (i, mount) in mounts.iter_mut().enumerate() {
                if !retained.contains(&i) {
                    mount.directory =
                        format!("/run/dodeploy-secrets/{}", &hash(&[&mount.original])[..12]);
                    relocated.insert(mount.original.clone(), mount.path());
                }
            }
            if relocated.is_empty() {
                continue;
            }
            let plan = self.units.get_mut(&unit.name).unwrap();
            for (key, binding) in &mut plan.env {
                if let Some(value) = unit.env.get(key)
                    && secret_file_base(key, value).is_some()
                    && let Some(path) = relocated.get(value.trim())
                {
                    *binding = Binding::Plain(literal(path));
                }
            }
            for (original, path) in relocated {
                let hardcoded = unit
                    .command
                    .iter()
                    .flatten()
                    .chain(unit.entrypoint.iter().flatten())
                    .chain(unit.healthcheck.iter().flat_map(|h| h.command.iter()))
                    .any(|arg| arg.contains(&original));
                let message = format!(
                    "service {}: Cloud Run cannot mount multiple secrets in one directory; secret {} is mounted at {} and its *_FILE variable points there",
                    comment(&unit.name),
                    comment(&original),
                    comment(&path)
                );
                if unit
                    .secret_mounts
                    .iter()
                    .any(|mount| mount.target == original)
                {
                    self.defer(format!(
                        "service {}: Cloud Run cannot mount multiple secrets in one directory; secret {} is mounted at {}; update the application to read the mounted path",
                        comment(&unit.name),
                        comment(&original),
                        comment(&path)
                    ));
                } else if hardcoded {
                    self.defer(format!(
                        "{message}; update commands that read the original path"
                    ));
                } else {
                    self.defer(format!(
                        "{message}; confirm the application reads the updated path from that variable"
                    ));
                }
            }
        }
    }
}

fn indent(text: &str, prefix: &str) -> String {
    text.lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn list(values: &[String]) -> String {
    format!("[{}]", values.join(", "))
}

pub(super) fn service_account_id(ir: &ProjectIR, unit: &ComputeUnit) -> String {
    let h = hash(&[&ir.meta.name, &unit.name]);
    let stem = tf_name(&unit.name);
    let stem = stem[..stem.len().min(18)].trim_end_matches('-');
    format!("dd-{stem}-{}", &h[..8])
}

impl Plan<'_> {
    pub fn has_secrets(&self) -> bool {
        !self.secrets.is_empty()
    }

    pub fn has_discovery(&self) -> bool {
        let uses_project = |t: &Template| {
            t.parts
                .iter()
                .any(|(expr, value)| *expr && value == "data.google_project.dodeploy.number")
        };
        self.units.values().any(|u| {
            !u.calls.is_empty()
                || u.env.values().any(|binding| match binding {
                    Binding::Plain(t) => uses_project(t),
                    Binding::Secret(_) => false,
                })
        }) || self
            .secrets
            .iter()
            .any(|s| s.value.contains("${data.google_project.dodeploy.number}"))
    }

    fn internal_discovery(&self) -> bool {
        self.units.values().any(|u| {
            u.calls
                .iter()
                .any(|name| self.service(name).is_some_and(|target| !is_public(target)))
        })
    }

    pub fn has_registry(&self) -> bool {
        self.ir
            .compute
            .iter()
            .any(|u| rendered(u) && needs_image(u))
    }

    pub fn apis(&self) -> Vec<&'static str> {
        let mut apis = Vec::new();
        if self.ir.compute.iter().any(rendered) {
            apis.push("iam.googleapis.com");
        }
        if self.has_secrets() {
            apis.push("secretmanager.googleapis.com");
        }
        if self.has_registry() {
            apis.push("artifactregistry.googleapis.com");
        }
        if self.internal_discovery() {
            apis.push("dns.googleapis.com");
        }
        apis
    }

    pub fn network(&self) -> String {
        if !self.internal_discovery() {
            return String::new();
        }
        let name = quote(&gcp_name_with_suffix(&self.ir.meta.name, "-run-dns"));
        format!(
            r#"resource "google_dns_managed_zone" "dodeploy-run" {{
  name       = {name}
  dns_name   = "run.app."
  visibility = "private"
  private_visibility_config {{
    networks {{
      network_url = google_compute_network.main.id
    }}
  }}
  depends_on = [google_project_service.apis["dns.googleapis.com"]]
}}

resource "google_dns_record_set" "dodeploy-run" {{
  name         = "run.app."
  managed_zone = google_dns_managed_zone.dodeploy-run.name
  type         = "A"
  ttl          = 300
  rrdatas      = ["199.36.153.8", "199.36.153.9", "199.36.153.10", "199.36.153.11"]
}}

resource "google_dns_record_set" "dodeploy-run-wildcard" {{
  name         = "*.run.app."
  managed_zone = google_dns_managed_zone.dodeploy-run.name
  type         = "CNAME"
  ttl          = 300
  rrdatas      = ["run.app."]
}}

resource "google_dns_record_set" "dodeploy-run-regional" {{
  name         = "*.${{var.region}}.run.app."
  managed_zone = google_dns_managed_zone.dodeploy-run.name
  type         = "CNAME"
  ttl          = 300
  rrdatas      = ["run.app."]
}}"#
        )
    }

    pub fn compute(&self) -> String {
        let ir = self.ir;
        let mut blocks = Vec::new();
        blocks.extend(self.deferred.iter().cloned());

        if self.has_discovery() {
            blocks.push("data \"google_project\" \"dodeploy\" {}".to_string());
        }
        if self.has_registry() {
            let id = bounded(&format!("{}-images", gcp_name(&ir.meta.name)), 63);
            blocks.push(format!(
                r#"# Create the registry first, then build and push images before applying Cloud Run:
# terraform apply -target=google_artifact_registry_repository.dodeploy
resource "google_artifact_registry_repository" "dodeploy" {{
  location      = var.region
  repository_id = {}
  format        = "DOCKER"
  depends_on    = [google_project_service.apis["artifactregistry.googleapis.com"]]
}}"#,
                quote(&id)
            ));
        }

        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            let label = tf_name(&unit.name);
            blocks.push(format!(
                r#"resource "google_service_account" "{label}" {{
  account_id   = {}
  display_name = {}
  depends_on   = [google_project_service.apis["iam.googleapis.com"]]
}}"#,
                quote(&service_account_id(ir, unit)),
                quote(&format!("DoDeploy runtime for {}", bounded(&unit.name, 63)))
            ));
            if self.has_registry() && needs_image(unit) {
                blocks.push(format!(
                    r#"resource "google_artifact_registry_repository_iam_member" "{label}" {{
  location   = google_artifact_registry_repository.dodeploy.location
  repository = google_artifact_registry_repository.dodeploy.name
  role       = "roles/artifactregistry.reader"
  member     = google_service_account.{label}.member
}}"#
                ));
            }
        }

        for secret in &self.secrets {
            let label = &secret.label;
            let unit = tf_name(&secret.unit);
            let protection = if production(ir) {
                "\n  deletion_protection = true"
            } else {
                ""
            };
            blocks.push(format!(
                r#"resource "google_secret_manager_secret" "{label}" {{
  secret_id = {}{protection}
  replication {{
    auto {{}}
  }}
  depends_on = [google_project_service.apis["secretmanager.googleapis.com"]]
}}

resource "google_secret_manager_secret_version" "{label}" {{
  secret      = google_secret_manager_secret.{label}.id
  secret_data = {}
}}

resource "google_secret_manager_secret_iam_member" "{label}" {{
  secret_id = google_secret_manager_secret.{label}.id
  role      = "roles/secretmanager.secretAccessor"
  member    = google_service_account.{unit}.member
}}"#,
                quote(&secret.cloud_id),
                secret.value
            ));
        }

        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            blocks.push(self.compute_unit(unit));
        }

        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            for target_name in &self.units[&unit.name].calls {
                let Some(target) = self.service(target_name) else {
                    continue;
                };
                if is_public(target) {
                    continue;
                }
                let caller = tf_name(&unit.name);
                let target_label = tf_name(&target.name);
                let label = format!("invoke-{}", &hash(&[&unit.name, &target.name])[..12]);
                blocks.push(format!(
                    r#"resource "google_cloud_run_v2_service_iam_member" "{label}" {{
  name     = google_cloud_run_v2_service.{target_label}.name
  location = var.region
  role     = "roles/run.invoker"
  member   = google_service_account.{caller}.member
}}"#
                ));
            }
        }
        blocks.join("\n\n")
    }

    fn compute_unit(&self, unit: &ComputeUnit) -> String {
        let ir = self.ir;
        let label = tf_name(&unit.name);
        let plan = &self.units[&unit.name];
        let job = is_job(unit);
        let worker_pool = is_continuous_worker(unit);
        let mut prefix = Vec::new();
        let image = if needs_image(unit) {
            prefix.push(format!(
                "# TODO(dodeploy): service {}: build and push the published image, then set TF_VAR_{label}_image",
                comment(&unit.name)
            ));
            format!("var.{label}_image")
        } else {
            quote(unit.image.as_deref().unwrap_or(""))
        };

        let mut container = vec![format!("image = {image}")];
        if let Some(entrypoint) = &unit.entrypoint {
            container.push(format!(
                "command = {}",
                list(&entrypoint.iter().map(|s| quote(s)).collect::<Vec<_>>())
            ));
        }
        if let Some(command) = &unit.command {
            container.push(format!(
                "args = {}",
                list(&command.iter().map(|s| quote(s)).collect::<Vec<_>>())
            ));
        }
        if !job
            && !worker_pool
            && crate::providers::runtime::internal_or_public_port(unit).is_some()
        {
            container.push(format!(
                "ports {{\n  container_port = {}\n}}",
                served_port(unit)
            ));
        }

        let mut dependencies = vec![
            "google_project_service.apis[\"run.googleapis.com\"]".to_string(),
            format!("google_service_account.{label}"),
        ];
        if self.has_registry() && needs_image(unit) {
            dependencies.push(format!(
                "google_artifact_registry_repository_iam_member.{label}"
            ));
        }

        for (key, binding) in &plan.env {
            if reserved_env(unit, key) {
                continue;
            }
            match binding {
                Binding::Plain(value) => container.push(format!(
                    "env {{\n  name  = {}\n  value = {}\n}}",
                    quote(key),
                    value.render()
                )),
                Binding::Secret(index) => {
                    let secret = &self.secrets[*index].label;
                    container.push(format!(
                        "env {{\n  name = {}\n  value_source {{\n    secret_key_ref {{\n      secret  = google_secret_manager_secret.{secret}.secret_id\n      version = google_secret_manager_secret_version.{secret}.version\n    }}\n  }}\n}}",
                        quote(key)
                    ));
                }
            }
        }

        if !job
            && !worker_pool
            && let Some(health) = &unit.healthcheck
        {
            let port = served_port(unit);
            let period = health.interval_seconds.clamp(2, 240);
            let timeout = health.timeout_seconds.clamp(1, period);
            let failures = health.retries.clamp(1, 240);
            let probe = match crate::topology::healthcheck_path(unit) {
                Some(path) => format!(
                    "http_get {{\n    path = {}\n    port = {port}\n  }}",
                    quote(&path)
                ),
                None => format!("tcp_socket {{\n    port = {port}\n  }}"),
            };
            container.push(format!(
                "startup_probe {{\n  period_seconds    = {period}\n  timeout_seconds   = {timeout}\n  failure_threshold = {failures}\n  {probe}\n}}"
            ));
        }

        let mut volumes = Vec::new();
        for (i, mount) in plan.mounts.iter().enumerate() {
            let secret = &self.secrets[mount.secret].label;
            let name = format!("secret-{i}");
            container.push(format!(
                "volume_mounts {{\n  name       = {}\n  mount_path = {}\n}}",
                quote(&name),
                quote(&mount.directory)
            ));
            volumes.push(format!(
                "volumes {{\n  name = {}\n  secret {{\n    secret = google_secret_manager_secret.{secret}.secret_id\n    items {{\n      path    = {}\n      version = google_secret_manager_secret_version.{secret}.version\n    }}\n  }}\n}}",
                quote(&name),
                quote(&mount.file)
            ));
        }

        for secret in self.secrets.iter().filter(|s| s.unit == unit.name) {
            dependencies.push(format!(
                "google_secret_manager_secret_version.{}",
                secret.label
            ));
            dependencies.push(format!(
                "google_secret_manager_secret_iam_member.{}",
                secret.label
            ));
        }
        for name in &plan.datastores {
            if let Some(d) = self.datastore(name) {
                let dl = tf_name(&d.name);
                if relational(d) {
                    dependencies.push(format!("google_sql_database_instance.{dl}"));
                    if self
                        .identities
                        .get(name)
                        .is_some_and(|identity| !identity.default_user)
                    {
                        dependencies.push(format!("google_sql_user.{dl}"));
                    }
                    for db_label in self.database_labels(d) {
                        dependencies.push(format!("google_sql_database.{db_label}"));
                    }
                } else if d.engine == DatastoreEngine::Redis {
                    dependencies.push(format!("google_redis_instance.{dl}"));
                }
            }
        }
        if !plan.calls.is_empty() && self.internal_discovery() {
            dependencies.push("google_dns_record_set.dodeploy-run".to_string());
            dependencies.push("google_dns_record_set.dodeploy-run-wildcard".to_string());
            dependencies.push("google_dns_record_set.dodeploy-run-regional".to_string());
        }

        let mut template = vec![format!(
            "service_account = google_service_account.{label}.email"
        )];
        template.push(format!(
            "containers {{\n{}\n}}",
            indent(&container.join("\n"), "  ")
        ));
        template.extend(volumes);
        template.push(
            "vpc_access {\n  egress = \"PRIVATE_RANGES_ONLY\"\n  network_interfaces {\n    network    = google_compute_network.main.name\n    subnetwork = google_compute_subnetwork.main.name\n  }\n}"
                .to_string(),
        );
        if job {
            if production(ir) {
                template.push("max_retries = 3".to_string());
            }
        } else if worker_pool {
            // Worker pools define their instance count at the resource level.
        } else if production(ir) {
            template.push(
                "scaling {\n  min_instance_count = 2\n  max_instance_count = 10\n}".to_string(),
            );
        } else {
            template.push("scaling {\n  max_instance_count = 3\n}".to_string());
        }

        let mut attrs = vec![
            format!("name     = {}", quote(&cloud_name(unit))),
            "location = var.region".to_string(),
        ];
        if worker_pool {
            let instances = if production(ir) { 2 } else { 1 };
            attrs.push("launch_stage = \"BETA\"".to_string());
            attrs.push(format!(
                "scaling {{\n  scaling_mode          = \"MANUAL\"\n  manual_instance_count = {instances}\n}}"
            ));
        } else if !job {
            let ingress = if is_public(unit) {
                "INGRESS_TRAFFIC_ALL"
            } else {
                "INGRESS_TRAFFIC_INTERNAL_ONLY"
            };
            attrs.push(format!("ingress  = \"{ingress}\""));
        }
        if production(ir) {
            attrs.push("deletion_protection = true".to_string());
        }
        let body = template.join("\n\n");
        if job {
            attrs.push(format!(
                "template {{\n  template {{\n{}\n  }}\n}}",
                indent(&body, "    ")
            ));
        } else {
            attrs.push(format!("template {{\n{}\n}}", indent(&body, "  ")));
        }
        if self.has_discovery() && !job && !worker_pool {
            attrs.push(format!(
                "lifecycle {{\n  precondition {{\n    condition     = {} + 1 + length(data.google_project.dodeploy.number) <= 63\n    error_message = \"Cloud Run service name is too long for its deterministic DNS name; shorten the service name.\"\n  }}\n}}",
                cloud_name(unit).len()
            ));
        }
        let dependencies: Vec<String> = dependencies
            .into_iter()
            .collect::<IndexSet<_>>()
            .into_iter()
            .collect();
        attrs.push(format!("depends_on = {}", list(&dependencies)));
        let header_count = attrs
            .iter()
            .take_while(|attr| !attr.starts_with("template {"))
            .count();
        let header = attrs[..header_count].join("\n");
        attrs.drain(..header_count);
        attrs.insert(0, header);
        let kind = if job {
            "google_cloud_run_v2_job"
        } else if worker_pool {
            "google_cloud_run_v2_worker_pool"
        } else {
            "google_cloud_run_v2_service"
        };
        let mut result = String::new();
        for line in prefix {
            result.push_str(&line);
            result.push('\n');
        }
        result.push_str(&format!(
            "resource \"{kind}\" \"{label}\" {{\n{}\n}}",
            indent(&attrs.join("\n\n"), "  ")
        ));
        result
    }

    fn default_database(d: &Datastore, name: &str) -> bool {
        (d.engine == DatastoreEngine::Postgres && name == "postgres")
            || (d.engine == DatastoreEngine::Mysql && name == "mysql")
    }

    fn database_entries(&self, d: &Datastore) -> Vec<(String, String)> {
        let label = tf_name(&d.name);
        let Some(databases) = self.databases.get(&d.name) else {
            return Vec::new();
        };
        let primary = &self.identities[&d.name].database;
        databases
            .iter()
            .filter(|db| !Self::default_database(d, db))
            .map(|db| {
                let db_label = if db == primary {
                    label.clone()
                } else {
                    format!("{label}-{}", &hash(&[&d.name, db])[..12])
                };
                (db_label, db.clone())
            })
            .collect()
    }

    fn database_labels(&self, d: &Datastore) -> Vec<String> {
        self.database_entries(d)
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    }

    pub fn database_extras(&self, d: &Datastore) -> String {
        let label = tf_name(&d.name);
        let mut blocks = Vec::new();
        let protection = if production(self.ir) {
            "\n\n  lifecycle {\n    prevent_destroy = true\n  }"
        } else {
            ""
        };
        for (db_label, db) in self.database_entries(d) {
            blocks.push(format!(
                "resource \"google_sql_database\" \"{db_label}\" {{\n  name     = {}\n  instance = google_sql_database_instance.{label}.name{protection}\n}}",
                quote(&db)
            ));
        }
        let identity = &self.identities[&d.name];
        if !identity.default_user {
            let host = if d.engine == DatastoreEngine::Mysql {
                "\n  host     = \"%\""
            } else {
                ""
            };
            blocks.push(format!(
                "resource \"google_sql_user\" \"{label}\" {{\n  name     = {}\n  instance = google_sql_database_instance.{label}.name\n  password = {}{host}{protection}\n}}",
                quote(&identity.username),
                identity.password()
            ));
        }
        blocks.join("\n\n")
    }

    pub fn variables(&self) -> String {
        let mut out = self.extra_vars.join("\n");
        for secret in &self.secrets {
            if let Some(variable) = &secret.variable {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "variable \"{variable}\" {{\n  type        = string\n  sensitive   = true\n  nullable    = false\n  description = {}\n  validation {{\n    condition     = try(length(var.{variable}) > 0, false)\n    error_message = \"Supply a non-empty secret value.\"\n  }}\n}}\n",
                    quote(&format!(
                        "Secret for service {}; set through TF_VAR_{variable}",
                        secret.unit
                    ))
                ));
            }
        }
        out
    }

    pub fn outputs(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.has_registry() {
            out.push(
                "output \"artifact_registry_url\" {\n  value = \"${var.region}-docker.pkg.dev/${google_artifact_registry_repository.dodeploy.project}/${google_artifact_registry_repository.dodeploy.repository_id}\"\n}"
                    .to_string(),
            );
            let width = self
                .ir
                .compute
                .iter()
                .filter(|u| rendered(u) && needs_image(u))
                .map(|u| quote(&u.name).chars().count())
                .max()
                .unwrap_or(0);
            let entries = self
                .ir
                .compute
                .iter()
                .filter(|u| rendered(u) && needs_image(u))
                .map(|u| {
                    let label = tf_name(&u.name);
                    format!(
                        "    {:width$} = \"${{var.region}}-docker.pkg.dev/${{google_artifact_registry_repository.dodeploy.project}}/${{google_artifact_registry_repository.dodeploy.repository_id}}/{label}\"",
                        quote(&u.name)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            out.push(format!(
                "output \"artifact_registry_images\" {{\n  description = \"Suggested repository path for each locally built service; append a tag or digest.\"\n  value = {{\n{entries}\n  }}\n}}"
            ));
        }
        if production(self.ir) {
            for d in self
                .ir
                .datastores
                .iter()
                .filter(|d| d.engine == DatastoreEngine::Redis)
            {
                let label = tf_name(&d.name);
                out.push(format!(
                    "output \"cache_{label}_ca_certs\" {{\n  value = [for cert in google_redis_instance.{label}.server_ca_certs : cert.cert]\n}}"
                ));
            }
        }
        out
    }
}

impl Plan<'_> {
    pub fn add_deployment_diagnostics(&mut self) {
        let ir = self.ir;
        for unit in ir.compute.iter().filter(|u| rendered(u)) {
            if unit.kind == ComputeKind::Worker && unit.execution.is_none() {
                self.defer(format!(
                    "service {}: Cloud Run job runs a finite task and does not run continuously; for a continuous worker set Compose label dodeploy.execution=continuous or JSON execution=\"continuous\"; for a finite task set dodeploy.execution=one-shot or JSON execution=\"one-shot\" and configure how the job is started",
                    comment(&unit.name)
                ));
            } else if unit.execution.is_some() && unit.kind != ComputeKind::Worker {
                self.warn(format!(
                    "service {}: execution setting applies only to workers and was ignored",
                    comment(&unit.name)
                ));
            }
            if is_continuous_worker(unit) && unit.healthcheck.is_some() {
                self.defer(format!(
                    "service {}: Cloud Run worker pools do not support the generated health check; monitor this continuous worker separately",
                    comment(&unit.name)
                ));
            }
            if let Some(image) = &unit.image {
                if needs_image(unit) {
                    self.warn(format!(
                        "service {}: image {} requires a published image; set TF_VAR_{}_image",
                        comment(&unit.name),
                        comment(image),
                        tf_name(&unit.name)
                    ));
                } else if production(ir) && image_digest(image).is_none() {
                    self.warn(format!(
                        "service {}: production image is not pinned by digest; use an immutable @sha256 digest",
                        comment(&unit.name)
                    ));
                }
            }
            let name = cloud_name(unit);
            if name != tf_name(&unit.name) {
                self.warn(format!(
                    "service {}: Cloud Run name shortened to {}",
                    comment(&unit.name),
                    comment(&name)
                ));
            }
            if production(ir) && is_public(unit) {
                self.warn(format!(
                    "service {}: Cloud Run serves HTTPS; grant roles/run.invoker to intended callers or explicitly allow public access if the application requires it",
                    comment(&unit.name)
                ));
            }
        }
        for d in &ir.datastores {
            if supported(d) && datastore_name(d) != tf_name(&d.name) {
                self.warn(format!(
                    "datastore {}: GCP name shortened to {}",
                    comment(&d.name),
                    comment(&datastore_name(d))
                ));
            }
        }
        if self.internal_discovery() {
            self.defer(
                "internal Cloud Run calls require Google-signed identity tokens; configure calling applications to send an ID token for the destination service URL".to_string(),
            );
        }

        let mut database_labels = IndexSet::new();
        let mut errors = Vec::new();
        for d in ir.datastores.iter().filter(|d| relational(d)) {
            for label in self.database_labels(d) {
                if !database_labels.insert(label.clone()) {
                    errors.push(format!(
                        "Cloud SQL database resource label {} is duplicated; rename the conflicting datastore",
                        comment(&label)
                    ));
                }
            }
        }
        for error in errors {
            self.error(error);
        }
    }
}
