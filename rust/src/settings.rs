use std::collections::BTreeMap;
use std::path::Path;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;

use crate::hcl::{align_files, quote, tf_name};
use crate::ir::{DatastoreContract, Diagnostic, DiagnosticStage, ProjectIR, ProviderId};
use crate::terraform;

pub(crate) const SETTINGS: &str = ".dodeploy-settings.json";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Settings {
    pub provider: ProviderId,
    pub region: Option<String>,
    pub environment: Option<String>,
    pub azure_legacy_container_apps: Option<bool>,
    #[serde(default)]
    pub databases: BTreeMap<String, DatabaseSettings>,
    #[serde(default)]
    pub resources: BTreeMap<String, BTreeMap<String, Value>>,
    #[serde(default)]
    pub password_variables: BTreeMap<String, String>,
    pub backend: Option<Backend>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DatabaseSettings {
    pub username: Option<String>,
    pub database: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Backend {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub config: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
pub(crate) struct Loaded {
    pub settings: Settings,
    /// Content to save when settings were supplied from another location.
    pub copy: Option<Vec<u8>>,
}

pub(crate) fn load(
    out: &str,
    explicit: Option<&str>,
    previous: Option<&str>,
) -> Result<Option<Loaded>, String> {
    let output = crate::write::output_path(out);
    if let Ok(metadata) = std::fs::metadata(output)
        && !metadata.is_dir()
    {
        return Err(format!(
            "cannot create output directory: {} exists and is not a directory",
            output.display()
        ));
    }
    let destination = output.join(SETTINGS);
    let existing = crate::write::read_regular(&destination)?;
    let previous_path = previous.map(|dir| crate::write::output_path(dir).join(SETTINGS));
    let previous_content = match &previous_path {
        Some(path) => crate::write::read_regular(path)?,
        None => None,
    };

    let (content, copy, source) = if let Some(explicit) = explicit {
        let path = Path::new(explicit);
        let content = crate::write::read_regular(path)?
            .ok_or_else(|| format!("cannot read settings file: {explicit}"))?;
        if let Some(existing) = &existing
            && existing != &content
        {
            return Err(format!(
                "settings file {explicit} differs from {}; update the destination settings or use only one of these files",
                destination.display()
            ));
        }
        let copy = existing.is_none().then(|| content.clone());
        (content, copy, explicit.to_string())
    } else if let Some(content) = existing {
        if let Some(previous_content) = previous_content
            && previous_content != content
        {
            return Err(format!(
                "destination settings differ from the previous deployment's settings in {}",
                previous_path.unwrap().display()
            ));
        }
        (content, None, destination.display().to_string())
    } else if let Some(content) = previous_content {
        (
            content.clone(),
            Some(content),
            previous_path.unwrap().display().to_string(),
        )
    } else {
        return Ok(None);
    };

    let settings: Settings = serde_json::from_slice(&content)
        .map_err(|error| format!("invalid settings file {source}: {error}"))?;
    settings
        .validate()
        .map_err(|error| format!("invalid settings file {source}: {error}"))?;
    Ok(Some(Loaded { settings, copy }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Bool,
    Lifecycle,
}

fn allowed(kind: &str, attribute: &str) -> Option<Kind> {
    use Kind::*;
    let entries: &[(&str, Kind)] = match kind {
        "aws_db_instance" => &[
            ("identifier", Text),
            ("username", Text),
            ("db_name", Text),
            ("storage_encrypted", Bool),
            ("kms_key_id", Text),
            ("snapshot_identifier", Text),
            ("deletion_protection", Bool),
            ("prevent_destroy", Lifecycle),
        ],
        "aws_docdb_cluster" => &[
            ("cluster_identifier", Text),
            ("master_username", Text),
            ("storage_encrypted", Bool),
            ("kms_key_id", Text),
            ("snapshot_identifier", Text),
            ("deletion_protection", Bool),
            ("prevent_destroy", Lifecycle),
        ],
        "aws_docdb_cluster_instance" => &[("identifier", Text), ("prevent_destroy", Lifecycle)],
        "aws_elasticache_replication_group" => &[
            ("replication_group_id", Text),
            ("at_rest_encryption_enabled", Bool),
            ("kms_key_id", Text),
            ("snapshot_name", Text),
            ("prevent_destroy", Lifecycle),
        ],
        "aws_db_subnet_group" | "aws_elasticache_subnet_group" | "aws_docdb_subnet_group" => {
            &[("name", Text), ("name_prefix", Text)]
        }
        "aws_s3_bucket" => &[("bucket", Text), ("prevent_destroy", Lifecycle)],
        "google_sql_database_instance" => &[
            ("name", Text),
            ("encryption_key_name", Text),
            ("deletion_protection", Bool),
            ("prevent_destroy", Lifecycle),
        ],
        "google_sql_database"
        | "google_sql_user"
        | "google_redis_instance"
        | "google_storage_bucket" => &[("name", Text), ("prevent_destroy", Lifecycle)],
        "azurerm_postgresql_flexible_server" | "azurerm_mysql_flexible_server" => &[
            ("name", Text),
            ("administrator_login", Text),
            ("zone", Text),
            ("prevent_destroy", Lifecycle),
        ],
        "azurerm_postgresql_flexible_server_database"
        | "azurerm_mysql_flexible_database"
        | "azurerm_redis_cache"
        | "azurerm_storage_account"
        | "azurerm_storage_container" => &[("name", Text), ("prevent_destroy", Lifecycle)],
        "azurerm_resource_group"
        | "azurerm_virtual_network"
        | "azurerm_subnet"
        | "azurerm_container_app_environment" => &[("name", Text)],
        _ => &[],
    };
    entries
        .iter()
        .find(|(name, _)| *name == attribute)
        .map(|(_, kind)| *kind)
}

fn resource_provider(kind: &str) -> Option<ProviderId> {
    if kind.starts_with("aws_") {
        Some(ProviderId::Aws)
    } else if kind.starts_with("google_") {
        Some(ProviderId::Gcp)
    } else if kind.starts_with("azurerm_") {
        Some(ProviderId::Azure)
    } else {
        None
    }
}

fn literal(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(quote(text)),
        Value::Bool(value) => Ok(value.to_string()),
        _ => Err("expected a string, boolean, or null".to_string()),
    }
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        if let Some(region) = &self.region
            && region.trim().is_empty()
        {
            return Err("region must not be empty".to_string());
        }
        if let Some(environment) = &self.environment {
            if self.provider == ProviderId::Gcp {
                return Err("environment is supported only for AWS and Azure".to_string());
            }
            let valid = !environment.is_empty()
                && environment.len() <= 8
                && environment
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && !environment.starts_with('-')
                && !environment.ends_with('-')
                && !environment.contains("--");
            if !valid {
                return Err(
                    "environment must be 1-8 lowercase letters, digits, or single hyphens, and must start and end with a letter or digit".to_string(),
                );
            }
        }
        if self.azure_legacy_container_apps.is_some() && self.provider != ProviderId::Azure {
            return Err("azureLegacyContainerApps is supported only for Azure".to_string());
        }
        for (name, database) in &self.databases {
            for (field, value) in [
                ("username", &database.username),
                ("database", &database.database),
            ] {
                if let Some(value) = value {
                    let valid = !value.is_empty()
                        && value
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
                    if !valid {
                        return Err(format!(
                            "databases.{name}.{field} must contain only ASCII letters, digits, underscores, or hyphens"
                        ));
                    }
                }
            }
        }
        for (address, attributes) in &self.resources {
            let Some((kind, label)) = address.split_once('.') else {
                return Err(format!(
                    "resources.{address}: expected a Terraform resource address such as aws_db_instance.db"
                ));
            };
            if label.is_empty() || resource_provider(kind) != Some(self.provider) {
                return Err(format!(
                    "resources.{address}: resource does not belong to provider {}",
                    self.provider.as_str()
                ));
            }
            for (attribute, value) in attributes {
                let Some(expected) = allowed(kind, attribute) else {
                    return Err(format!(
                        "resources.{address}.{attribute}: unsupported setting"
                    ));
                };
                let valid = match expected {
                    Kind::Text => {
                        value.is_null()
                            || value.as_str().is_some_and(|text| !text.trim().is_empty())
                    }
                    Kind::Bool | Kind::Lifecycle => value.is_boolean(),
                };
                if !valid {
                    return Err(format!(
                        "resources.{address}.{attribute}: invalid value type or empty value"
                    ));
                }
            }
            if attributes.get("name").is_some_and(|v| !v.is_null())
                && attributes.get("name_prefix").is_some_and(|v| !v.is_null())
            {
                return Err(format!(
                    "resources.{address}: name and name_prefix cannot both be set"
                ));
            }
        }
        for (name, variable) in &self.password_variables {
            if !crate::credentials::valid_variable(variable) {
                return Err(format!(
                    "passwordVariables.{name}: invalid Terraform variable name"
                ));
            }
        }
        if let Some(backend) = &self.backend {
            let expected = match self.provider {
                ProviderId::Aws => "s3",
                ProviderId::Gcp => "gcs",
                ProviderId::Azure => "azurerm",
            };
            if backend.kind != "local" && backend.kind != expected {
                return Err(format!(
                    "backend.type must be {expected} or local for {}",
                    self.provider.as_str()
                ));
            }
            let keys: &[&str] = match backend.kind.as_str() {
                "local" => &["path"],
                "s3" => &[
                    "bucket",
                    "key",
                    "region",
                    "encrypt",
                    "kms_key_id",
                    "dynamodb_table",
                    "use_lockfile",
                    "profile",
                ],
                "gcs" => &["bucket", "prefix", "kms_encryption_key"],
                "azurerm" => &[
                    "resource_group_name",
                    "storage_account_name",
                    "container_name",
                    "key",
                    "subscription_id",
                    "tenant_id",
                    "use_azuread_auth",
                ],
                _ => &[],
            };
            for (key, value) in &backend.config {
                if !keys.contains(&key.as_str()) {
                    return Err(format!(
                        "backend.config.{key}: unsupported setting; store backend credentials outside the settings file"
                    ));
                }
                let boolean = matches!(
                    key.as_str(),
                    "encrypt" | "use_lockfile" | "use_azuread_auth"
                );
                if (boolean && !value.is_boolean()) || (!boolean && !value.is_string()) {
                    return Err(format!("backend.config.{key}: invalid value type"));
                }
            }
        }
        Ok(())
    }

    /// Apply logical database identities before rendering so that generated
    /// connections use the same names.
    pub fn apply_database_identities(&self, ir: &mut ProjectIR) -> Result<(), String> {
        for (name, settings) in &self.databases {
            let Some(datastore) = ir.datastores.iter().find(|d| &d.name == name) else {
                return Err(format!(
                    "{SETTINGS}: databases.{name} does not match a datastore; update or remove this setting"
                ));
            };
            if !matches!(
                datastore.engine,
                crate::ir::DatastoreEngine::Postgres | crate::ir::DatastoreEngine::Mysql
            ) {
                return Err(format!(
                    "{SETTINGS}: databases.{name} requires a PostgreSQL or MySQL datastore"
                ));
            }
            let original = crate::providers::shared::database_identity(ir, datastore);
            let index = match ir
                .datastore_contracts
                .iter()
                .position(|contract| &contract.name == name)
            {
                Some(index) => index,
                None => {
                    ir.datastore_contracts.push(DatastoreContract {
                        name: name.clone(),
                        username: None,
                        database: None,
                    });
                    ir.datastore_contracts.len() - 1
                }
            };
            if let Some(username) = &settings.username {
                ir.datastore_contracts[index].username = Some(username.clone());
            }
            if let Some(database) = &settings.database {
                ir.datastore_contracts[index].database = Some(database.clone());
            }

            let relational: Vec<String> = ir
                .datastores
                .iter()
                .filter(|d| {
                    matches!(
                        d.engine,
                        crate::ir::DatastoreEngine::Postgres | crate::ir::DatastoreEngine::Mysql
                    )
                })
                .map(|d| d.name.clone())
                .collect();

            // Keep application URLs consistent with the preserved database identity.
            for unit in &mut ir.compute {
                let mut referenced = std::collections::BTreeSet::new();
                for (key, value) in &unit.env {
                    if relational.contains(value)
                        && (key.to_ascii_uppercase().ends_with("HOST")
                            || key.to_ascii_uppercase().ends_with("HOSTNAME"))
                    {
                        referenced.insert(value.clone());
                    }
                    for url in crate::topology::parse_urls(value) {
                        if relational.iter().any(|db| db == url.host) {
                            referenced.insert(url.host.to_string());
                        }
                    }
                }
                if referenced.is_empty() {
                    for dependency in &unit.depends_on {
                        if relational.contains(dependency) {
                            referenced.insert(dependency.clone());
                        }
                    }
                }
                if referenced.is_empty() && relational.len() == 1 {
                    referenced.insert(relational[0].clone());
                }
                if referenced.len() == 1 && referenced.contains(name) {
                    for (key, value) in &mut unit.env {
                        let replacement = match key.to_ascii_uppercase().as_str() {
                            "DB_USER" | "DB_USERNAME" | "DATABASE_USER" | "DATABASE_USERNAME"
                            | "POSTGRES_USER" | "POSTGRESQL_USER" | "PGUSER" | "MYSQL_USER"
                            | "MARIADB_USER" => settings.username.as_ref().filter(|_| {
                                original.username.as_ref().is_none_or(|old| old == value)
                            }),
                            "DB_NAME"
                            | "DB_DATABASE"
                            | "DATABASE_NAME"
                            | "POSTGRES_DB"
                            | "POSTGRESQL_DATABASE"
                            | "PGDATABASE"
                            | "MYSQL_DATABASE"
                            | "MARIADB_DATABASE" => settings.database.as_ref().filter(|_| {
                                original.database.as_ref().is_none_or(|old| old == value)
                            }),
                            _ => None,
                        };
                        if let Some(replacement) = replacement {
                            *value = replacement.clone();
                        }
                    }
                }
                for value in unit.env.values_mut() {
                    if let Some(updated) = rewrite_input_url(
                        value,
                        name,
                        original.username.as_deref(),
                        settings.username.as_deref(),
                        original.database.as_deref(),
                        settings.database.as_deref(),
                    ) {
                        *value = updated;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn apply_passwords(
        &self,
        ir: &ProjectIR,
        mappings: &mut crate::credentials::PasswordMappings,
    ) -> Result<Vec<Diagnostic>, String> {
        let mut diagnostics = Vec::new();
        for (name, variable) in &self.password_variables {
            let datastore = ir
                .datastores
                .iter()
                .find(|d| &d.name == name)
                .ok_or_else(|| {
                    format!("{SETTINGS}: passwordVariables.{name} does not match a datastore")
                })?;
            let family = crate::credentials::family(self.provider, datastore).ok_or_else(|| {
                format!("{SETTINGS}: passwordVariables.{name}: datastore has no password variable")
            })?;
            let label = tf_name(name);
            let entry = mappings
                .values_mut()
                .find(|mapping| mapping.family == family && tf_name(&mapping.datastore) == label)
                .ok_or_else(|| format!("{SETTINGS}: no password mapping for {name}"))?;
            if &entry.variable != variable {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Render,
                    format!(
                        "{SETTINGS} changes the password variable for datastore {name:?} from var.{} to var.{variable}; copy the existing password to the new variable before planning",
                        entry.variable
                    ),
                ));
                entry.variable = variable.clone();
            }
        }

        let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
        for datastore in &ir.datastores {
            let Some(family) = crate::credentials::family(self.provider, datastore) else {
                continue;
            };
            if let Some(mapping) = mappings.values().find(|mapping| {
                mapping.family == family && tf_name(&mapping.datastore) == tf_name(&datastore.name)
            }) && let Some(previous) =
                seen.insert(mapping.variable.as_str(), datastore.name.as_str())
            {
                // Legacy GCP instances may retain their original shared password.
                let configured = self.password_variables.contains_key(&datastore.name)
                    || self.password_variables.contains_key(previous);
                if configured {
                    return Err(format!(
                        "{SETTINGS}: datastores {previous:?} and {:?} would share password variable {}",
                        datastore.name, mapping.variable
                    ));
                }
            }
        }
        for variable in self.password_variables.values() {
            if matches!(
                variable.as_str(),
                "project_name"
                    | "environment"
                    | "region"
                    | "vpc_cidr"
                    | "certificate_arn"
                    | "alarm_email"
                    | "nat_gateway_per_az"
                    | "azure_legacy_container_apps"
            ) {
                return Err(format!(
                    "{SETTINGS}: password variable {variable} conflicts with a fixed Terraform variable"
                ));
            }
        }
        Ok(diagnostics)
    }

    pub fn apply(&self, files: &mut IndexMap<String, String>) -> Result<Vec<Diagnostic>, String> {
        let mut diagnostics = Vec::new();
        if let Some(environment) = &self.environment {
            set_variable_default(files, "environment", &quote(environment))?;
        }
        if let Some(legacy) = self.azure_legacy_container_apps {
            set_variable_default(files, "azure_legacy_container_apps", &legacy.to_string())?;
        }

        for (address, attributes) in &self.resources {
            let mut found = false;
            for content in files.values_mut() {
                let blocks = terraform::blocks(content);
                if let Some(block) = blocks.iter().find(|block| {
                    block.kind == "resource"
                        && block.labels.len() == 2
                        && format!("{}.{}", block.labels[0], block.labels[1]) == *address
                }) {
                    let mut body = content[block.start..block.end].to_string();
                    let kind = &block.labels[0];
                    for (attribute, value) in attributes {
                        if attribute == "prevent_destroy" {
                            body = set_prevent_destroy(&body, value.as_bool().unwrap());
                        } else {
                            let rendered = if value.is_null() {
                                None
                            } else {
                                Some(literal(value)?)
                            };
                            body = set_attribute(&body, attribute, rendered.as_deref())?;
                        }
                        let encryption_disabled = matches!(
                            attribute.as_str(),
                            "storage_encrypted" | "at_rest_encryption_enabled"
                        ) && value == &Value::Bool(false);
                        if encryption_disabled {
                            diagnostics.push(Diagnostic::manual_requirement(
                                DiagnosticStage::Render,
                                format!(
                                    "{address} retains unencrypted storage through {SETTINGS}; migrate it to encrypted storage and remove this exception"
                                ),
                            ));
                        }
                    }
                    if kind.ends_with("_subnet_group")
                        && attributes
                            .get("name_prefix")
                            .is_some_and(|value| !value.is_null())
                        && !attributes.contains_key("name")
                    {
                        body = set_attribute(&body, "name", None)?;
                    }
                    content.replace_range(block.start..block.end, &body);
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(format!(
                    "{SETTINGS}: resources.{address} is not generated; update or remove this setting if the resource was intentionally removed"
                ));
            }
        }

        if let Some(backend) = &self.backend {
            apply_backend(files, backend)?;
        }
        *files = align_files(std::mem::take(files));
        Ok(diagnostics)
    }
}

fn set_attribute(body: &str, name: &str, value: Option<&str>) -> Result<String, String> {
    let mut result = body.to_string();
    if let Some((start, end)) = terraform::find_attribute(body, name) {
        match value {
            Some(value) => {
                let indent: String = body[start..end]
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .collect();
                result.replace_range(start..end, &format!("{indent}{name} = {value}"));
            }
            None => {
                let end = if body.as_bytes().get(end) == Some(&b'\n') {
                    end + 1
                } else {
                    end
                };
                result.replace_range(start..end, "");
            }
        }
    } else if let Some(value) = value {
        let open = body
            .find('\n')
            .ok_or_else(|| format!("cannot set {name}: expected a multiline Terraform block"))?;
        result.insert_str(open + 1, &format!("  {name} = {value}\n"));
    }
    Ok(result)
}

fn set_prevent_destroy(body: &str, value: bool) -> String {
    let mut result = body.to_string();
    let open = body.find('{').unwrap_or(0);
    let inner_end = body.len().saturating_sub(1);
    let inner = &body[open + 1..inner_end];
    if let Some(lifecycle) = terraform::blocks(inner)
        .into_iter()
        .find(|block| block.kind == "lifecycle")
    {
        let start = open + 1 + lifecycle.start;
        let end = open + 1 + lifecycle.end;
        let mut block = body[start..end].to_string();
        if let Some((a, b)) = terraform::find_attribute(&block, "prevent_destroy") {
            block.replace_range(a..b, &format!("    prevent_destroy = {value}"));
        } else {
            let position = block.find('\n').map_or(block.len(), |n| n + 1);
            block.insert_str(position, &format!("    prevent_destroy = {value}\n"));
        }
        result.replace_range(start..end, &block);
    } else {
        let prefix = result[..inner_end].trim_end().len();
        result.replace_range(
            prefix..inner_end,
            &format!("\n\n  lifecycle {{\n    prevent_destroy = {value}\n  }}\n"),
        );
    }
    result
}

fn set_variable_default(
    files: &mut IndexMap<String, String>,
    name: &str,
    value: &str,
) -> Result<(), String> {
    for content in files.values_mut() {
        if let Some(block) = terraform::blocks(content).into_iter().find(|block| {
            block.kind == "variable" && block.labels.first().is_some_and(|label| label == name)
        }) {
            let body = set_attribute(&content[block.start..block.end], "default", Some(value))?;
            content.replace_range(block.start..block.end, &body);
            return Ok(());
        }
    }
    Err(format!(
        "{SETTINGS}: generated output does not declare variable {name}"
    ))
}

fn backend_todo(message: &str) -> bool {
    let message = message.trim();
    let message = message
        .strip_prefix("# TODO(dodeploy): ")
        .unwrap_or(message);
    message.starts_with(
        "configure the Azure remote state backend with a private, encrypted storage account",
    ) || message.starts_with("initialize the S3 backend with state locking")
}

impl Backend {
    pub(crate) fn complete(&self) -> bool {
        let required: &[&str] = match self.kind.as_str() {
            "s3" => &["bucket", "key", "region"],
            "gcs" => &["bucket"],
            "azurerm" => &[
                "resource_group_name",
                "storage_account_name",
                "container_name",
                "key",
            ],
            _ => &[],
        };
        required.iter().all(|key| self.config.contains_key(*key))
            && (self.kind != "s3"
                || self.config.get("use_lockfile") == Some(&Value::Bool(true))
                || self.config.contains_key("dynamodb_table"))
    }
}

impl Settings {
    pub fn remove_resolved_backend_diagnostics(&self, diagnostics: &mut Vec<Diagnostic>) {
        if self.backend.as_ref().is_some_and(Backend::complete) {
            diagnostics.retain(|diagnostic| !backend_todo(&diagnostic.message));
        }
    }
}

fn apply_backend(files: &mut IndexMap<String, String>, backend: &Backend) -> Result<(), String> {
    for content in files.values_mut() {
        let mut cleaned = String::with_capacity(content.len());
        for line in content.split_inclusive('\n') {
            let trimmed = line.trim();
            let obsolete = matches!(
                trimmed,
                "# Partial S3 backend — supply bucket, key, and region via -backend-config or backend.hcl."
                    | "# Enable state locking before initializing:"
                    | "#   Terraform >= 1.10: -backend-config=\"use_lockfile=true\""
                    | "#   Terraform 1.9:     -backend-config=\"dynamodb_table=<lock-table>\""
                    | "# Create a private, versioned Cloud Storage bucket before initializing."
                    | "# terraform init -backend-config=\"bucket=YOUR_STATE_BUCKET\""
                    | "# Azure Storage encrypts state at rest and uses blob leases for state locking."
                    | "# Pass -backend-config with resource_group_name, storage_account_name, container_name and key."
            ) || trimmed
                .starts_with("# Cloud Storage encrypts state and the GCS backend");
            if !obsolete {
                cleaned.push_str(line);
            }
        }
        *content = cleaned;
    }
    if backend.complete() {
        for content in files.values_mut() {
            *content = content
                .split_inclusive('\n')
                .filter(|line| !backend_todo(line))
                .collect();
        }
    }

    let mut replacement = format!("  backend \"{}\" {{\n", backend.kind);
    for (key, value) in &backend.config {
        replacement.push_str(&format!("    {key} = {}\n", literal(value)?));
    }
    replacement.push_str("  }");

    let mut inserted = false;
    for content in files.values_mut() {
        let terraform_blocks: Vec<_> = terraform::blocks(content)
            .into_iter()
            .filter(|block| block.kind == "terraform")
            .collect();
        for block in terraform_blocks.into_iter().rev() {
            let body = &content[block.start..block.end];
            let Some(open) = body.find('{') else {
                continue;
            };
            let inner_start = block.start + open + 1;
            let inner_end = block.end - 1;
            let existing: Vec<_> = terraform::blocks(&content[inner_start..inner_end])
                .into_iter()
                .filter(|nested| nested.kind == "backend" || nested.kind == "cloud")
                .collect();
            if !existing.is_empty() {
                for nested in existing.into_iter().rev() {
                    let start = inner_start + nested.start;
                    let end = inner_start + nested.end;
                    let text = if inserted { "" } else { replacement.as_str() };
                    content.replace_range(start..end, text);
                    inserted = true;
                }
            }
        }
    }
    if !inserted {
        for content in files.values_mut() {
            if let Some(block) = terraform::blocks(content)
                .into_iter()
                .find(|block| block.kind == "terraform")
            {
                let end = block.end - 1;
                content.insert_str(end, &format!("\n{replacement}\n"));
                inserted = true;
                break;
            }
        }
    }
    if inserted {
        Ok(())
    } else {
        Err(format!(
            "{SETTINGS}: generated output has no terraform block for backend settings"
        ))
    }
}

/// Rewrite a single input connection URL that refers to the configured database.
fn rewrite_input_url(
    value: &str,
    datastore: &str,
    original_user: Option<&str>,
    user: Option<&str>,
    original_database: Option<&str>,
    database: Option<&str>,
) -> Option<String> {
    let (scheme, rest) = value.split_once("://")?;
    if !matches!(scheme, "postgres" | "postgresql" | "mysql" | "mariadb") {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    // Passwords are normally percent-encoded; locate the user-info separator
    // before the host.
    let at = rest[..authority_end].rfind('@');
    let (userinfo, host_start) = match at {
        Some(at) => (Some(&rest[..at]), at + 1),
        None => (None, 0),
    };
    let authority = &rest[host_start..authority_end];
    let host = authority.split(':').next().unwrap_or(authority);
    if host != datastore {
        return None;
    }

    let mut updated_userinfo = userinfo.map(str::to_string);
    if let (Some(info), Some(user)) = (userinfo, user) {
        let (current, password) = match info.split_once(':') {
            Some((current, password)) => (current, Some(password)),
            None => (info, None),
        };
        if original_user.is_none_or(|original| original == current) {
            updated_userinfo = Some(match password {
                Some(password) => format!("{user}:{password}"),
                None => user.to_string(),
            });
        }
    }

    let suffix = &rest[authority_end..];
    let mut updated_suffix = suffix.to_string();
    if let Some(database) = database
        && let Some(path) = suffix.strip_prefix('/')
    {
        let end = path.find(['?', '#']).unwrap_or(path.len());
        let current = &path[..end];
        if original_database.is_none_or(|original| original == current) {
            updated_suffix = format!("/{database}{}", &path[end..]);
        }
    }

    let mut result = format!("{scheme}://");
    if let Some(info) = updated_userinfo {
        result.push_str(&info);
        result.push('@');
    }
    result.push_str(authority);
    result.push_str(&updated_suffix);
    Some(result)
}
