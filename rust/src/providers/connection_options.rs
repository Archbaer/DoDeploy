use crate::ir::{ComputeUnit, DatastoreEngine, ProviderId};
use indexmap::IndexSet;

pub(crate) const CA_VARIABLE: &str = "dodeploy_database_ca_certificate";
pub(crate) const CA_DIRECTORY: &str = "/run/dodeploy-ca";
pub(crate) const CA_PATH: &str = "/run/dodeploy-ca/ca.pem";

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    /// Query string including the leading `?`, or an empty string.
    pub query: String,
    pub verifies_certificate: bool,
    pub custom_ca_path: bool,
    pub upgraded_tls: bool,
}

fn allowed(engine: DatastoreEngine, name: &str) -> bool {
    let common = matches!(name, "sslmode" | "ssl" | "tls" | "connect_timeout");
    common
        || match engine {
            DatastoreEngine::Postgres => matches!(
                name,
                "sslrootcert"
                    | "application_name"
                    | "client_encoding"
                    | "options"
                    | "keepalives"
                    | "keepalives_idle"
                    | "keepalives_interval"
                    | "keepalives_count"
                    | "tcp_user_timeout"
                    | "target_session_attrs"
                    | "channel_binding"
                    | "ssl_min_protocol_version"
                    | "ssl_max_protocol_version"
                    | "sslnegotiation"
                    | "gssencmode"
                    | "load_balance_hosts"
                    | "search_path"
                    | "schema"
                    | "currentschema"
                    | "connection_limit"
                    | "pool_timeout"
                    | "pgbouncer"
                    | "socket_timeout"
                    | "statement_timeout"
                    | "lock_timeout"
            ),
            DatastoreEngine::Mysql => matches!(
                name,
                "ssl-mode"
                    | "ssl_mode"
                    | "sslrootcert"
                    | "ssl-ca"
                    | "ssl_ca"
                    | "sslca"
                    | "charset"
                    | "characterencoding"
                    | "connecttimeout"
                    | "connectiontimeout"
                    | "socket_timeout"
                    | "sockettimeout"
                    | "parsetime"
                    | "loc"
                    | "timezone"
                    | "servertimezone"
                    | "useunicode"
                    | "verifyservercertificate"
                    | "requiressl"
                    | "usessl"
            ),
            DatastoreEngine::Redis => matches!(
                name,
                "ssl_cert_reqs"
                    | "ssl_ca_certs"
                    | "ssl_check_hostname"
                    | "socket_timeout"
                    | "socket_connect_timeout"
                    | "decode_responses"
                    | "health_check_interval"
                    | "retry_on_timeout"
                    | "max_connections"
                    | "client_name"
            ),
            DatastoreEngine::Mongodb | DatastoreEngine::Other => matches!(
                name,
                "tlscafile"
                    | "retrywrites"
                    | "authsource"
                    | "replicaset"
                    | "directconnection"
                    | "appname"
                    | "connecttimeoutms"
                    | "sockettimeoutms"
                    | "serverselectiontimeoutms"
            ),
        }
}

fn is_ca_option(name: &str) -> bool {
    matches!(
        name,
        "sslrootcert" | "ssl-ca" | "ssl_ca" | "sslca" | "ssl_ca_certs" | "tlscafile"
    )
}

/// Preserve connection options that cannot redirect the connection or carry credentials.
pub(crate) fn connection_options(
    engine: DatastoreEngine,
    original: Option<&str>,
) -> Result<Options, String> {
    let default = if engine == DatastoreEngine::Postgres {
        "?sslmode=require"
    } else {
        ""
    };
    let Some(original) = original.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(Options {
            query: default.to_string(),
            ..Options::default()
        });
    };
    if original.contains('#') {
        return Err("the original connection URL contains an unsupported fragment".to_string());
    }
    let Some((_, query)) = crate::providers::connections::url_suffix(original).split_once('?')
    else {
        return Ok(Options {
            query: default.to_string(),
            ..Options::default()
        });
    };
    let mut kept: Vec<String> = Vec::new();
    let mut seen = IndexSet::new();
    let mut result = Options::default();
    let mut has_sslmode = false;
    let mut has_ca = false;

    for param in query.split('&').filter(|p| !p.is_empty()) {
        if param.contains(';') || param.chars().any(char::is_control) {
            return Err(
                "the original connection URL contains an unsupported query parameter".to_string(),
            );
        }
        let (raw_name, raw_value) = param.split_once('=').unwrap_or((param, ""));
        let name = crate::providers::connections::decode_parameter(raw_name);
        let value = crate::providers::connections::decode_parameter(raw_value);
        if !allowed(engine, &name) {
            return Err(
                "the original connection URL contains an unsupported query parameter".to_string(),
            );
        }
        if !seen.insert(name.clone()) {
            return Err("the original connection URL repeats a connection option".to_string());
        }
        if value.contains("://") || value.chars().any(char::is_control) {
            return Err(
                "the original connection URL contains an unsupported query parameter".to_string(),
            );
        }
        let mut preserved = param.to_string();
        match name.as_str() {
            "sslmode" | "ssl-mode" | "ssl_mode" => {
                if name == "sslmode" {
                    has_sslmode = true;
                }
                match value.as_str() {
                    "verify-ca" | "verify-full" | "verify_ca" | "verify_identity" => {
                        result.verifies_certificate = true;
                    }
                    "require" | "required" => {}
                    "disable" | "disabled" | "allow" | "prefer" | "preferred" => {
                        result.upgraded_tls = true;
                        let secure = match name.as_str() {
                            "sslmode" => "require",
                            _ => "REQUIRED",
                        };
                        preserved = format!("{raw_name}={secure}");
                    }
                    _ => {
                        return Err(
                            "the original connection URL specifies an unsupported TLS mode"
                                .to_string(),
                        );
                    }
                }
            }
            "ssl"
            | "tls"
            | "usessl"
            | "requiressl"
            | "verifyservercertificate"
            | "ssl_check_hostname" => {
                if matches!(value.as_str(), "false" | "0" | "no" | "off" | "disable") {
                    return Err(
                        "the original connection URL disables TLS verification or encryption"
                            .to_string(),
                    );
                }
                if name == "verifyservercertificate" && value == "true" {
                    result.verifies_certificate = true;
                }
            }
            "ssl_cert_reqs" => match value.as_str() {
                "required" | "cert_required" | "2" => result.verifies_certificate = true,
                _ => {
                    return Err(
                        "the original connection URL specifies an unsupported TLS mode".to_string(),
                    );
                }
            },
            _ => {}
        }
        if is_ca_option(&name) {
            has_ca = true;
            result.custom_ca_path = raw_value != "system";
        }
        kept.push(preserved);
    }

    if engine == DatastoreEngine::Postgres && !has_sslmode {
        kept.push("sslmode=require".to_string());
    }
    if result.verifies_certificate && engine == DatastoreEngine::Postgres && !has_ca {
        kept.push(format!("sslrootcert={CA_PATH}"));
    }
    if !kept.is_empty() {
        result.query = format!("?{}", kept.join("&"));
    }
    Ok(result)
}

/// Environment variable that carries the provider CA certificate.
pub(crate) fn ca_env_name(unit: &ComputeUnit) -> String {
    let mut name = "DODEPLOY_DATABASE_CA_CERT".to_string();
    let mut suffix = 2;
    while unit.env.contains_key(&name)
        || unit.secrets.contains(&name)
        || unit
            .env
            .keys()
            .any(|key| crate::providers::connections::effective_secret_name(unit, key) == name)
    {
        name = format!("DODEPLOY_DATABASE_CA_CERT_{suffix}");
        suffix += 1;
    }
    name
}

pub(crate) fn ca_variable(provider: ProviderId) -> String {
    let description = match provider {
        ProviderId::Aws => {
            "PEM CA certificate bundle for database TLS verification; download the Amazon RDS global bundle from https://truststore.pki.rds.amazonaws.com/global/global-bundle.pem (or the DocumentDB bundle for DocumentDB)"
        }
        _ => {
            "PEM CA certificate bundle for database TLS verification; supply the current Microsoft root certificates used by Azure Database for PostgreSQL or MySQL"
        }
    };
    format!(
        "variable \"{CA_VARIABLE}\" {{\n  type        = string\n  nullable    = false\n  description = {}\n  validation {{\n    condition     = strcontains(var.{CA_VARIABLE}, \"-----BEGIN CERTIFICATE-----\") && strcontains(var.{CA_VARIABLE}, \"-----END CERTIFICATE-----\") && !strcontains(var.{CA_VARIABLE}, \"PRIVATE KEY\")\n    error_message = \"Supply a PEM CA certificate bundle without private keys.\"\n  }}\n}}\n\n",
        crate::hcl::quote(description)
    )
}
