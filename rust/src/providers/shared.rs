use crate::ir::{
    Datastore, DatastoreEngine, Diagnostic, DiagnosticSeverity, DiagnosticStage, ProjectIR,
    ProviderId,
};

/// Shared gap-detection: finds references to a database in env/secret values
/// when no datastore service is declared in the IR.
pub fn find_database_hints(ir: &ProjectIR) -> Vec<String> {
    let mut hints = Vec::new();
    for unit in &ir.compute {
        for secret in &unit.secrets {
            if is_db_secret_key(secret) {
                hints.push(secret.clone());
            }
        }
        for value in unit.env.values() {
            if has_connection_url(value) {
                hints.push(value.clone());
            }
        }
    }
    hints
}

fn is_db_secret_key(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    ["DATABASE_URL", "DB_", "POSTGRES", "MYSQL", "REDIS", "MONGO"]
        .iter()
        .any(|needle| upper.contains(needle))
}

fn has_connection_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [
        "postgres://",
        "postgresql://",
        "mysql://",
        "maria://",
        "redis://",
        "mongo://",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseVersion {
    pub version: String,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn resolve_database_version(provider: ProviderId, datastore: &Datastore) -> DatabaseVersion {
    let raw = datastore.version.as_deref();
    let numeric = raw.and_then(parse_version_prefix);
    let parts: Vec<&str> = numeric
        .map(|value| value.split('.').collect())
        .unwrap_or_default();
    let postgres = datastore.engine == DatastoreEngine::Postgres;
    let family: Option<String> = if postgres {
        parts.first().map(|part| (*part).to_string())
    } else if parts.len() >= 2 {
        Some(numeric_version_twoparts(&parts))
    } else {
        None
    };
    let supported = match family.as_deref() {
        Some(family) if postgres => family.parse::<u32>().is_ok_and(|value| {
            value
                >= if provider == ProviderId::Azure {
                    11
                } else {
                    10
                }
                && value <= 17
        }),
        Some(family) => ["5.7", "8.0", "8.4"].contains(&family),
        None => false,
    };
    let selected = if supported {
        family
            .as_deref()
            .unwrap_or(if postgres { "16" } else { "8.0" })
    } else if postgres {
        "16"
    } else {
        "8.0"
    };
    let version = if provider == ProviderId::Gcp {
        format!(
            "{}_{}",
            if postgres { "POSTGRES" } else { "MYSQL" },
            selected.replace('.', "_")
        )
    } else if provider == ProviderId::Azure && !postgres && selected == "8.0" {
        "8.0.21".to_string()
    } else {
        selected.to_string()
    };
    let diagnostics = if raw.is_some() && !supported {
        vec![Diagnostic {
            stage: DiagnosticStage::Render,
            severity: DiagnosticSeverity::Warning,
            message: format!(
                "datastore \"{}\": cannot safely map {} version \"{}\" to {}; using generator default \"{}\". Review engine compatibility before applying.",
                datastore.name,
                engine_str(datastore.engine),
                raw.unwrap_or_default(),
                provider.as_str(),
                version
            ),
            rule_id: None,
        }]
    } else {
        Vec::new()
    };
    DatabaseVersion {
        version,
        diagnostics,
    }
}

fn numeric_version_twoparts(parts: &[&str]) -> String {
    format!("{}.{}", parts[0], parts[1])
}

fn engine_str(engine: DatastoreEngine) -> &'static str {
    match engine {
        DatastoreEngine::Postgres => "postgres",
        DatastoreEngine::Mysql => "mysql",
        DatastoreEngine::Redis => "redis",
        DatastoreEngine::Mongodb => "mongodb",
        DatastoreEngine::Other => "other",
    }
}

/// Match the numeric prefix of a container image tag, rejecting unknown
/// pre-release suffixes. Mirrors the TS regex:
/// `^(\d+(?:\.\d+){0,2})(?:-(?:alpine[\d.]*|bookworm|bullseye|trixie|oracle(?:linux)?[\d.]*))?$`
fn parse_version_prefix(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let mut pos = 0;
    if !take_digits(bytes, &mut pos) {
        return None;
    }
    let mut dot_groups = 0;
    while pos < bytes.len() && bytes[pos] == b'.' {
        let next = pos + 1;
        let mut after = next;
        if !take_digits(bytes, &mut after) {
            break;
        }
        pos = after;
        dot_groups += 1;
        if dot_groups >= 2 {
            break;
        }
    }
    let prefix_end = pos;
    if pos == bytes.len() {
        return Some(&raw[..prefix_end]);
    }
    if bytes[pos] != b'-' {
        return None;
    }
    let suffix = &raw[pos + 1..];
    if valid_distro_suffix(suffix) {
        Some(&raw[..prefix_end])
    } else {
        None
    }
}

fn take_digits(bytes: &[u8], pos: &mut usize) -> bool {
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        *pos += 1;
    }
    *pos > start
}

fn valid_distro_suffix(suffix: &str) -> bool {
    if let Some(rest) = suffix.strip_prefix("alpine") {
        return rest.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    }
    if ["bookworm", "bullseye", "trixie"].contains(&suffix) {
        return true;
    }
    if let Some(rest) = suffix.strip_prefix("oracle") {
        let rest = rest.strip_prefix("linux").unwrap_or(rest);
        return rest.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn datastore(engine: DatastoreEngine, version: Option<&str>) -> Datastore {
        Datastore {
            name: "db".to_string(),
            engine,
            version: version.map(str::to_string),
            detected: true,
        }
    }

    #[test]
    fn maps_database_versions_like_ts() {
        let cases = [
            (
                ProviderId::Aws,
                DatastoreEngine::Postgres,
                Some("16.3-alpine3.20"),
                "16",
            ),
            (
                ProviderId::Gcp,
                DatastoreEngine::Postgres,
                Some("16-alpine"),
                "POSTGRES_16",
            ),
            (
                ProviderId::Azure,
                DatastoreEngine::Postgres,
                Some("15.6-bookworm"),
                "15",
            ),
            (
                ProviderId::Aws,
                DatastoreEngine::Mysql,
                Some("8.0.36-oraclelinux8"),
                "8.0",
            ),
            (
                ProviderId::Gcp,
                DatastoreEngine::Mysql,
                Some("8.4"),
                "MYSQL_8_4",
            ),
            (
                ProviderId::Azure,
                DatastoreEngine::Mysql,
                Some("8.0"),
                "8.0.21",
            ),
            (
                ProviderId::Azure,
                DatastoreEngine::Mysql,
                Some("5.7"),
                "5.7",
            ),
        ];
        for (provider, engine, version, expected) in cases {
            let result = resolve_database_version(provider, &datastore(engine, version));
            assert_eq!(
                result.version, expected,
                "{provider:?} {engine:?} {version:?}"
            );
            assert!(result.diagnostics.is_empty());
        }
    }

    #[test]
    fn rejects_unsafe_and_ambiguous_versions() {
        for version in ["latest", "banana", "99", "16-rc1", "16.1-custom"] {
            let result = resolve_database_version(
                ProviderId::Gcp,
                &datastore(DatastoreEngine::Postgres, Some(version)),
            );
            assert_eq!(result.version, "POSTGRES_16");
            assert_eq!(result.diagnostics.len(), 1);
            assert!(result.diagnostics[0].message.contains(version));
        }
        let azure_old = resolve_database_version(
            ProviderId::Azure,
            &datastore(DatastoreEngine::Postgres, Some("10-alpine")),
        );
        assert_eq!(azure_old.version, "16");
        assert!(!azure_old.diagnostics[0].message.contains("legacy"));
        for version in ["11", "8", "9.0"] {
            let result = resolve_database_version(
                ProviderId::Azure,
                &datastore(DatastoreEngine::Mysql, Some(version)),
            );
            assert_eq!(result.version, "8.0.21");
            assert_eq!(result.diagnostics.len(), 1);
        }
    }
}
