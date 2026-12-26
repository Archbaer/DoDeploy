use super::*;

fn is_database(datastore: &Datastore) -> bool {
    datastore.engine != DatastoreEngine::Redis
}

fn identifier(value: &str) -> String {
    let mut out: String = tf_name(value)
        .chars()
        .map(|ch| if ch == '-' { '_' } else { ch })
        .collect();
    if out.is_empty() {
        out.push_str("app");
    }
    out
}

/// The first datastore of each family retains the original password variable.
pub(super) fn admin_password_var(ir: &ProjectIR, datastore: &Datastore) -> String {
    let redis = datastore.engine == DatastoreEngine::Redis;
    let first = ir
        .datastores
        .iter()
        .find(|item| (item.engine == DatastoreEngine::Redis) == redis);
    if first.is_some_and(|item| item.name == datastore.name) {
        return if redis {
            "redis_password".to_string()
        } else {
            "db_password".to_string()
        };
    }
    let base = identifier(&datastore.name);
    let mut name = if redis {
        format!("{base}_redis_password")
    } else {
        format!("{base}_admin_password")
    };
    // Keep the name distinct from fixed variables.
    if fixed_variables().contains(&name.as_str()) {
        name.push_str("_generated");
    }
    name
}

pub(super) fn application_username(ir: &ProjectIR, datastore: &Datastore) -> String {
    let admin = if matches!(
        datastore.engine,
        DatastoreEngine::Postgres | DatastoreEngine::Mysql
    ) {
        database_identity(ir, datastore)
            .username
            .unwrap_or_else(|| "dodeploy".to_string())
    } else {
        "dodeploy".to_string()
    };
    let mut candidate = "dodeploy_app".to_string();
    let mut suffix = 2;
    while candidate.eq_ignore_ascii_case(&admin) {
        candidate = format!("dodeploy_app{suffix}");
        suffix += 1;
    }
    candidate
}

pub(super) fn application_password(datastore: &Datastore) -> String {
    format!("random_password.app_{}.result", tf_name(&datastore.name))
}

pub(super) fn uses_application_credentials(ir: &ProjectIR, datastore: &Datastore) -> bool {
    if !matches!(
        datastore.engine,
        DatastoreEngine::Postgres | DatastoreEngine::Mysql
    ) {
        return false;
    }
    let fargate = fargate_unit_indices(ir);
    let mut units = fargate.clone();
    units.extend(ec2_unit_indices(ir));
    units.extend(apprunner_unit_indices(ir));
    units.into_iter().any(|index| {
        let unit = &ir.compute[index];
        unit_secret_keys(unit).into_iter().any(|key| {
            (fargate.contains(&index) || injectable_runtime_secret(unit, key))
                && matches!(
                    resolve_connection(ir, unit, key),
                    Some(Ok(resolved)) if resolved.datastore.name == datastore.name
                )
        })
    })
}

pub(super) fn fixed_variables() -> &'static [&'static str] {
    &[
        "project_name",
        "environment",
        "region",
        "vpc_cidr",
        "certificate_arn",
        "db_password",
        "redis_password",
        "alarm_email",
        "nat_gateway_per_az",
    ]
}

pub(super) fn password_max_len(engine: DatastoreEngine) -> usize {
    match engine {
        DatastoreEngine::Postgres => 128,
        DatastoreEngine::Mysql => 41,
        DatastoreEngine::Redis => 128,
        DatastoreEngine::Mongodb | DatastoreEngine::Other => 100,
    }
}

pub(super) fn password_validation(var_name: &str, max_len: usize) -> String {
    format!(
        r#"  validation {{
    condition     = length(var.{var_name}) >= 8 && length(var.{var_name}) <= {max_len} && can(regex("^[ -~]+$", var.{var_name})) && !strcontains(var.{var_name}, "/") && !strcontains(var.{var_name}, "\"") && !strcontains(var.{var_name}, "@")
    error_message = "{var_name} must contain 8-{max_len} printable ASCII characters and must not contain /, double quotes, or @."
  }}
"#
    )
}

pub(super) fn redis_validation(var_name: &str) -> String {
    format!(
        r#"  validation {{
    condition     = can(regex("^[A-Za-z0-9!&#$^<>-]{{16,128}}$", var.{var_name}))
    error_message = "{var_name} must be 16-128 printable characters; allowed punctuation: ! & # $ ^ < > -"
  }}
"#
    )
}

pub(super) fn additional_password_variables(ir: &ProjectIR) -> String {
    let mut out = String::new();
    for datastore in &ir.datastores {
        let name = admin_password_var(ir, datastore);
        if name == "db_password" || name == "redis_password" {
            continue;
        }
        let description = format!(
            "Distinct password for datastore {} — set via TF_VAR_{name} or a secrets backend",
            datastore.name
        );
        let validation = if is_database(datastore) {
            password_validation(&name, password_max_len(datastore.engine))
        } else {
            redis_validation(&name)
        };
        out.push_str(&format!(
            "variable \"{name}\" {{\n  type        = string\n  sensitive   = true\n  description = {}\n{validation}}}\n\n",
            quote(&description)
        ));
    }
    out
}

pub(super) fn credential_preconditions(ir: &ProjectIR, datastore: &Datastore) -> String {
    let current = admin_password_var(ir, datastore);
    let mut others = Vec::new();
    for other in &ir.datastores {
        if other.name == datastore.name {
            break;
        }
        others.push(format!(
            "var.{current} != var.{}",
            admin_password_var(ir, other)
        ));
    }
    if others.is_empty() {
        return String::new();
    }
    format!(
        "\n\n  lifecycle {{\n    precondition {{\n      condition     = nonsensitive({})\n      error_message = \"Each datastore must use a distinct password; check var.{current}.\"\n    }}\n  }}",
        others.join(" && ")
    )
}

pub(super) fn application_credentials_section(ir: &ProjectIR, datastore: &Datastore) -> String {
    if !uses_application_credentials(ir, datastore) {
        return String::new();
    }
    let label = tf_name(&datastore.name);
    let username = application_username(ir, datastore);
    format!(
        "# TODO(dodeploy): create restricted database user {username} on {} before starting dependent ECS services; grant only the permissions the application needs.\nresource \"random_password\" \"app_{label}\" {{\n  length  = 32\n  special = false\n}}",
        json_string(&datastore.name)
    )
}

fn valid_identifier(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
}

pub(super) fn validate_database_identities(ir: &ProjectIR) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for datastore in &ir.datastores {
        if !matches!(
            datastore.engine,
            DatastoreEngine::Postgres | DatastoreEngine::Mysql
        ) {
            continue;
        }
        let identity = database_identity(ir, datastore);
        let postgres = datastore.engine == DatastoreEngine::Postgres;
        let (engine, user_setting, db_setting, max_db) = if postgres {
            ("PostgreSQL", "POSTGRES_USER", "POSTGRES_DB", 63)
        } else {
            ("MySQL", "MYSQL_USER", "MYSQL_DATABASE", 64)
        };
        if let Some(username) = identity.username {
            let lower = username.to_ascii_lowercase();
            let reserved = matches!(
                lower.as_str(),
                "rdsadmin" | "rdsrepladmin" | "rds_superuser" | "rds_superuser_role"
            ) || (!postgres
                && matches!(lower.as_str(), "mysql.sys" | "mysql.session"))
                || (postgres && (lower.starts_with("pg_") || lower.starts_with("rds_")));
            if !valid_identifier(&username, 16) || reserved {
                diagnostics.push(Diagnostic::error(
                    DiagnosticStage::Render,
                    format!(
                        "datastore {}: master username {} is invalid for Amazon RDS {engine}; set {user_setting} (or the username in the connection URL) to 1-16 ASCII letters, digits, or underscores, starting with a letter, and avoid reserved names",
                        quote(&datastore.name),
                        quote(&username)
                    ),
                ));
            }
        }
        if let Some(database) = identity.database {
            let lower = database.to_ascii_lowercase();
            let reserved = if postgres {
                matches!(lower.as_str(), "rdsadmin" | "template0" | "template1")
            } else {
                matches!(
                    lower.as_str(),
                    "information_schema" | "mysql" | "performance_schema" | "sys"
                )
            };
            if !valid_identifier(&database, max_db) || reserved {
                diagnostics.push(Diagnostic::error(
                    DiagnosticStage::Render,
                    format!(
                        "datastore {}: database name {} is invalid for Amazon RDS {engine}; set {db_setting} (or the database in the connection URL) to 1-{max_db} ASCII letters, digits, or underscores, starting with a letter, and avoid reserved names",
                        quote(&datastore.name),
                        quote(&database)
                    ),
                ));
            }
        }
    }
    diagnostics
}
