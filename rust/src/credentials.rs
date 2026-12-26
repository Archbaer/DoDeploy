use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::hcl::tf_name;
use crate::ir::{Datastore, DatastoreEngine, ProjectIR, ProviderId};
use crate::terraform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Family {
    Database,
    Redis,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PasswordMapping {
    pub datastore: String,
    pub family: Family,
    pub variable: String,
}

/// Mappings are retained after removal so that a different datastore does not
/// inherit a password that may still exist in the operator's variable files.
pub(crate) type PasswordMappings = BTreeMap<String, PasswordMapping>;

thread_local! {
    static ACTIVE: RefCell<Option<(ProviderId, PasswordMappings)>> = const { RefCell::new(None) };
}

struct Restore(Option<(ProviderId, PasswordMappings)>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        ACTIVE.with(|active| *active.borrow_mut() = previous);
    }
}

pub(crate) fn with_mappings<T>(
    provider: ProviderId,
    mappings: PasswordMappings,
    render: impl FnOnce() -> T,
) -> T {
    let previous = ACTIVE.with(|active| active.replace(Some((provider, mappings))));
    let _restore = Restore(previous);
    render()
}

pub(crate) fn family(provider: ProviderId, datastore: &Datastore) -> Option<Family> {
    match (provider, datastore.engine) {
        (ProviderId::Aws, DatastoreEngine::Redis) => Some(Family::Redis),
        (ProviderId::Aws, _) => Some(Family::Database),
        (_, DatastoreEngine::Postgres | DatastoreEngine::Mysql) => Some(Family::Database),
        _ => None,
    }
}

fn key(family: Family, label: &str) -> String {
    let prefix = match family {
        Family::Database => "database",
        Family::Redis => "redis",
    };
    format!("{prefix}:{label}")
}

pub(crate) fn valid_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn validate(mappings: &PasswordMappings) -> Result<(), String> {
    for (recorded, mapping) in mappings {
        if *recorded != key(mapping.family, &tf_name(&mapping.datastore)) {
            return Err(format!(
                "invalid password mapping key {recorded:?} in output manifest"
            ));
        }
        if !valid_variable(&mapping.variable) {
            return Err(format!(
                "invalid password variable for datastore {:?} in output manifest",
                mapping.datastore
            ));
        }
    }
    Ok(())
}

fn conventional(family: Family) -> &'static str {
    match family {
        Family::Database => "db_password",
        Family::Redis => "redis_password",
    }
}

fn dedicated(provider: ProviderId, datastore: &Datastore, family: Family) -> String {
    let base = match provider {
        ProviderId::Azure => {
            let mut out = String::new();
            for ch in datastore.name.chars() {
                if ch.is_ascii_alphanumeric() {
                    out.push(ch.to_ascii_lowercase());
                } else if !out.ends_with('_') {
                    out.push('_');
                }
            }
            let trimmed = out.trim_matches('_');
            let mut result = if trimmed.is_empty() {
                "secret".to_string()
            } else {
                trimmed.to_string()
            };
            if result.as_bytes()[0].is_ascii_digit() {
                result.insert_str(0, "s_");
            }
            result
        }
        _ => tf_name(&datastore.name).replace('-', "_"),
    };
    match family {
        Family::Database => format!("{base}_admin_password"),
        Family::Redis => format!("{base}_redis_password"),
    }
}

/// Allocate password variables while retaining every previously recorded mapping.
pub(crate) fn allocate(
    provider: ProviderId,
    ir: &ProjectIR,
    previous: Option<&PasswordMappings>,
) -> PasswordMappings {
    let mut result = previous.cloned().unwrap_or_default();
    let mut used: BTreeSet<String> = result.values().map(|m| m.variable.clone()).collect();

    for family_kind in [Family::Database, Family::Redis] {
        let stores: Vec<&Datastore> = ir
            .datastores
            .iter()
            .filter(|d| family(provider, d) == Some(family_kind))
            .collect();
        let had_family = result.values().any(|m| m.family == family_kind);
        for datastore in &stores {
            let id = key(family_kind, &tf_name(&datastore.name));
            if result.contains_key(&id) {
                continue;
            }
            let base = if !had_family && stores.len() == 1 {
                conventional(family_kind).to_string()
            } else {
                dedicated(provider, datastore, family_kind)
            };
            let mut variable = base.clone();
            let mut suffix = 2;
            while used.contains(&variable) {
                variable = format!("{base}_{suffix}");
                suffix += 1;
            }
            used.insert(variable.clone());
            result.insert(
                id,
                PasswordMapping {
                    datastore: datastore.name.clone(),
                    family: family_kind,
                    variable,
                },
            );
        }
    }
    result
}

/// Return the password variable selected for the current rendering.
pub(crate) fn password_var(
    provider: ProviderId,
    ir: &ProjectIR,
    datastore: &Datastore,
) -> Option<String> {
    let family = family(provider, datastore)?;
    let id = key(family, &tf_name(&datastore.name));
    let active = ACTIVE.with(|active| {
        active.borrow().as_ref().and_then(|(p, mappings)| {
            (*p == provider).then(|| mappings.get(&id).map(|m| m.variable.clone()))?
        })
    });
    active.or_else(|| {
        allocate(provider, ir, None)
            .get(&id)
            .map(|m| m.variable.clone())
    })
}

/// Recover mappings from manifests written before password tracking, and from
/// legacy output that has no manifest.
pub(crate) fn recover(
    provider: ProviderId,
    files: &IndexMap<String, String>,
    ir: &ProjectIR,
) -> Result<PasswordMappings, String> {
    let mut result = PasswordMappings::new();
    for resource in terraform::resources(files) {
        let (family, attr) = match (provider, resource.kind.as_str()) {
            (ProviderId::Aws, "aws_db_instance") => (Family::Database, "password"),
            (ProviderId::Aws, "aws_docdb_cluster") => (Family::Database, "master_password"),
            (ProviderId::Aws, "aws_elasticache_replication_group" | "aws_elasticache_cluster") => {
                (Family::Redis, "auth_token")
            }
            (
                ProviderId::Azure,
                "azurerm_postgresql_flexible_server" | "azurerm_mysql_flexible_server",
            ) => (Family::Database, "administrator_password"),
            (ProviderId::Gcp, "google_sql_database_instance") => {
                (Family::Database, "root_password")
            }
            _ => continue,
        };
        let Some(value) = terraform::attribute(&resource.body, attr) else {
            if resource.kind == "aws_elasticache_cluster" {
                continue;
            }
            return Err(format!(
                "cannot determine the existing password variable for {}; restore the previous configuration or generate into a separate directory",
                resource.address()
            ));
        };
        let variable = value
            .strip_prefix("var.")
            .filter(|name| valid_variable(name))
            .ok_or_else(|| {
                format!(
                    "cannot preserve the password mapping for {}: {attr} is not a single Terraform variable; set {attr} to the variable containing the existing password, copy that value into the variable file, and regenerate",
                    resource.address()
                )
            })?;
        let datastore = ir
            .datastores
            .iter()
            .find(|d| {
                self::family(provider, d) == Some(family) && tf_name(&d.name) == resource.label
            })
            .map(|d| d.name.clone())
            .unwrap_or_else(|| resource.label.clone());
        result.insert(
            key(family, &resource.label),
            PasswordMapping {
                datastore,
                family,
                variable: variable.to_string(),
            },
        );
    }
    Ok(result)
}

/// Check that the rendered datastore resources use the recorded variables.
pub(crate) fn verify(
    provider: ProviderId,
    ir: &ProjectIR,
    files: &IndexMap<String, String>,
    mappings: &PasswordMappings,
) -> Result<(), String> {
    let actual = recover(provider, files, ir)?;
    for datastore in &ir.datastores {
        let Some(family) = family(provider, datastore) else {
            continue;
        };
        let id = key(family, &tf_name(&datastore.name));
        if let (Some(expected), Some(found)) = (mappings.get(&id), actual.get(&id))
            && expected.variable != found.variable
        {
            return Err(format!(
                "password mapping for datastore {:?} would change from var.{} to var.{}; restore the previous output manifest and configuration, or copy the existing password to the new variable in your Terraform variable files and generate into a separate directory",
                datastore.name, expected.variable, found.variable
            ));
        }
    }
    Ok(())
}
