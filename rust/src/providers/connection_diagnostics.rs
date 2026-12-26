use indexmap::IndexSet;

use crate::ir::{
    Diagnostic, DiagnosticSeverity, DiagnosticStage, ProjectIR, ProviderId, RenderResult,
};
use crate::topology::parse_urls;
use crate::validation::q;

fn local_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    let unbracketed = lower.trim_start_matches('[').trim_end_matches(']');
    lower == "localhost"
        || lower.ends_with(".localhost")
        || unbracketed.parse::<std::net::IpAddr>().is_ok()
        || matches!(
            lower.as_str(),
            "host.docker.internal" | "host.containers.internal"
        )
}

fn internal_name(host: &str) -> bool {
    if host.is_empty() || local_host(host) || host.contains(['$', '{', '}', '%', '\0']) {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    if lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".svc")
        || lower.ends_with(".cluster.local")
    {
        return true;
    }
    !host.contains('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn host_port(value: &str) -> Option<(&str, bool)> {
    let value = value.trim();
    if value.is_empty() || value.contains("://") {
        return None;
    }
    match value.rsplit_once(':') {
        Some((host, port))
            if !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Some((host, true))
        }
        Some(_) => None,
        None => Some((value, false)),
    }
}

fn address_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    super::connections::host_prefix(key).is_some()
        || upper == "ADDRESS"
        || upper.ends_with("_ADDRESS")
        || upper.ends_with("_ADDR")
        || upper.ends_with("_ENDPOINT")
        || upper.ends_with("_ENDPOINTS")
        || upper.ends_with("_SERVER")
        || upper.ends_with("_SERVERS")
        || upper.ends_with("_BROKERS")
        || upper.ends_with("_BOOTSTRAP_SERVERS")
}

fn connection_urls(value: &str) -> Vec<crate::topology::ParsedUrl<'_>> {
    let mut urls = parse_urls(value);
    // A URL can also be embedded in another URL's path or query string.
    for (marker, _) in value.match_indices("://") {
        let start = value[..marker]
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            .last()
            .map_or(marker, |(index, _)| index);
        if start == marker {
            continue;
        }
        let tail = &value[marker + 3..];
        let end = tail
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',' | ';' | '|'
                    )
            })
            .map_or(value.len(), |index| marker + 3 + index);
        if let Some(url) = crate::topology::parse_raw_url(&value[start..end])
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    urls
}

fn hosts(key: &str, value: &str) -> Vec<String> {
    let mut result: IndexSet<String> = IndexSet::new();
    for url in connection_urls(value) {
        let scheme = url.scheme.to_ascii_lowercase();
        let base = scheme.strip_prefix("jdbc:").unwrap_or(&scheme);
        let network = matches!(
            base.split('+').next().unwrap_or(base),
            "http"
                | "https"
                | "ws"
                | "wss"
                | "tcp"
                | "udp"
                | "grpc"
                | "grpcs"
                | "postgres"
                | "postgresql"
                | "mysql"
                | "mariadb"
                | "maria"
                | "redis"
                | "rediss"
                | "mongo"
                | "mongodb"
                | "amqp"
                | "amqps"
                | "kafka"
                | "mqtt"
                | "mqtts"
                | "nats"
                | "smtp"
                | "smtps"
                | "ldap"
                | "ldaps"
                | "ftp"
                | "ssh"
                | "sqlserver"
                | "mssql"
                | "clickhouse"
                | "elasticsearch"
        );
        if network {
            result.insert(url.host.to_string());
        }
    }
    if address_key(key) && !value.contains("://") {
        for part in value.split(',') {
            if let Some((host, _)) = host_port(part) {
                result.insert(host.to_string());
            }
        }
    } else if !value.contains("://") {
        // A whole value or list consisting only of host:port pairs is a network address.
        let parts: Vec<_> = value.split(',').map(host_port).collect();
        if !parts.is_empty()
            && parts.iter().all(|part| {
                part.is_some_and(|(host, has_port)| {
                    has_port && host.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                })
            })
        {
            for (host, _) in parts.into_iter().flatten() {
                result.insert(host.to_string());
            }
        }
    }
    result.into_iter().collect()
}

fn mentions(message: &str, service: &str, key: &str) -> bool {
    let has = |text: &str| {
        message.contains(&q(text))
            || message
                .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
                .any(|token| token == text)
    };
    has(service) && has(key)
}

fn retains(rendered: &str, key: &str, host: &str) -> bool {
    let rendered = rendered.trim();
    let rendered = rendered
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(rendered);
    hosts(key, rendered)
        .iter()
        .any(|h| h == host || h.strip_suffix('.') == Some(host))
}

pub(super) fn add(provider: ProviderId, ir: &ProjectIR, result: &mut RenderResult) {
    if result
        .diagnostics
        .iter()
        .any(|d| d.severity == DiagnosticSeverity::Error)
        && result.files.is_empty()
    {
        return;
    }

    let known: IndexSet<&str> = ir
        .compute
        .iter()
        .map(|u| u.name.as_str())
        .chain(ir.datastores.iter().map(|d| d.name.as_str()))
        .collect();
    let aws_manual = (provider == ProviderId::Aws).then(|| super::aws::manual_secrets(ir));
    let gcp_states = if provider == ProviderId::Gcp {
        super::gcp::connection_states(ir)
    } else {
        Default::default()
    };

    let mut deferred: Vec<String> = result
        .diagnostics
        .iter()
        .filter(|d| d.is_manual_requirement())
        .map(|d| d.message.clone())
        .collect();
    for content in result.files.values() {
        deferred.extend(
            content
                .lines()
                .filter(|line| line.contains("TODO(dodeploy)"))
                .map(str::to_string),
        );
    }

    let mut additions = Vec::new();
    for (index, unit) in ir.compute.iter().enumerate() {
        for (key, value) in &unit.env {
            if let Some(base) = crate::topology::secret_file_base(key, value) {
                let upper = base.to_ascii_uppercase();
                let connection = [
                    "DATABASE_URL",
                    "DATABASE_DSN",
                    "DATABASE_URI",
                    "DB_URL",
                    "DB_DSN",
                    "REDIS_URL",
                    "REDIS_DSN",
                    "REDIS_URI",
                    "MONGODB_URL",
                    "MONGODB_URI",
                    "MONGO_URL",
                    "MONGO_DSN",
                ]
                .iter()
                .any(|name| upper == *name || upper.ends_with(&format!("_{name}")));
                if connection {
                    let manual = match provider {
                        ProviderId::Aws => aws_manual
                            .as_ref()
                            .is_some_and(|m| m.contains(&(index, base.to_string()))),
                        ProviderId::Azure => super::azure::connection_state(ir, unit, key, value).0,
                        ProviderId::Gcp => gcp_states
                            .get(&(unit.name.clone(), key.clone()))
                            .or_else(|| gcp_states.get(&(unit.name.clone(), base.to_string())))
                            .is_some_and(|(manual, _)| *manual),
                    };
                    let reported = deferred.iter().any(|message| {
                        (mentions(message, &unit.name, key) || mentions(message, &unit.name, base))
                            && !message.contains("translated")
                            && !message.contains("undefined Compose secret")
                    });
                    if manual && !reported {
                        // A file secret may intentionally contain an external connection.
                        // Report only when the project declares a compatible datastore.
                        let redis = upper.contains("REDIS");
                        let mongo = upper.contains("MONGO");
                        let compatible = ir.datastores.iter().any(|d| match d.engine {
                            crate::ir::DatastoreEngine::Redis => redis,
                            crate::ir::DatastoreEngine::Mongodb => mongo,
                            crate::ir::DatastoreEngine::Postgres
                            | crate::ir::DatastoreEngine::Mysql => !redis && !mongo,
                            crate::ir::DatastoreEngine::Other => false,
                        });
                        if compatible {
                            additions.push(Diagnostic::manual_requirement(
                                DiagnosticStage::Render,
                                format!(
                                    "service {} variable {}: unresolved connection supplied through a secret file; supply the deployed connection value",
                                    q(&unit.name),
                                    q(key)
                                ),
                            ));
                        }
                    }
                }
                continue;
            }
            let effective = super::connections::effective_secret_name(unit, key);
            for mut host in hosts(key, value) {
                if let Some(name) = host.strip_suffix('.')
                    && known.contains(name)
                {
                    host = name.to_string();
                }
                if host == unit.name || local_host(&host) {
                    continue;
                }
                let is_known = known.contains(host.as_str());
                if !is_known {
                    if ir.external_services.contains(&host) || !internal_name(&host) {
                        continue;
                    }
                    let already = deferred.iter().any(|message| {
                        mentions(message, &unit.name, key) && !message.contains("file secret")
                    });
                    if !already {
                        additions.push(Diagnostic::manual_requirement(
                            DiagnosticStage::Render,
                            format!(
                                "service {} variable {}: unresolved internal connection to {}; add the target service, correct the address, or declare the host as an external service",
                                q(&unit.name),
                                q(key),
                                q(&host)
                            ),
                        ));
                    }
                    continue;
                }

                let already = deferred.iter().any(|message| {
                    (mentions(message, &unit.name, key) || mentions(message, &unit.name, effective))
                        && !message.contains("file secret")
                });
                if already {
                    continue;
                }

                let unresolved = match provider {
                    ProviderId::Aws => {
                        if unit.secrets.contains(key) {
                            aws_manual.as_ref().is_some_and(|manual| {
                                manual.contains(&(index, effective.to_string()))
                            })
                        } else {
                            let translated = super::aws::translated_literals(ir, index, key, value);
                            retains(&translated, key, &host)
                        }
                    }
                    ProviderId::Azure => {
                        let (manual, translated) =
                            super::azure::connection_state(ir, unit, key, value);
                        manual
                            || translated
                                .as_deref()
                                .is_some_and(|translated| retains(translated, key, &host))
                    }
                    ProviderId::Gcp => gcp_states
                        .get(&(unit.name.clone(), effective.to_string()))
                        .is_some_and(|(manual, translated)| {
                            *manual
                                || translated
                                    .as_deref()
                                    .is_some_and(|translated| retains(translated, key, &host))
                        }),
                };
                let docker = provider == ProviderId::Aws
                    && !unit.secrets.contains(key)
                    && super::aws::docker_connection(ir, unit, &host);
                if unresolved && !docker {
                    additions.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Render,
                        format!(
                            "service {} variable {}: unresolved internal connection to {}; configure the deployed endpoint manually",
                            q(&unit.name),
                            q(key),
                            q(&host)
                        ),
                    ));
                }
            }
        }
    }
    result.diagnostics.extend(additions);
}
