use crate::hcl::quote;
use crate::ir::{ComputeUnit, ProjectIR};
use crate::providers::connections as common;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReferenceKind {
    Url,
    HostPort,
    Host,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reference<'a> {
    pub host: &'a str,
    pub kind: ReferenceKind,
    pub scheme: Option<&'a str>,
}

pub(crate) fn is_network_key(key: &str) -> bool {
    if common::host_prefix(key).is_some() || common::address_prefix(key).is_some() {
        return true;
    }
    let upper = key.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "HOSTS" | "SERVERS" | "BROKERS" | "UPSTREAM" | "UPSTREAMS" | "PGHOSTADDR"
    ) {
        return true;
    }
    [
        "_HOSTS",
        "_HOSTADDR",
        "_SERVERS",
        "_ADDRESSES",
        "_ENDPOINTS",
        "_BROKERS",
        "_BROKER",
        "_NODES",
        "_UPSTREAM",
        "_UPSTREAMS",
        "_PEERS",
        "_URL",
        "_URLS",
        "_URI",
        "_DSN",
        "_ORIGINS",
    ]
    .iter()
    .any(|suffix| upper.ends_with(suffix))
}

fn network_scheme(scheme: &str) -> bool {
    let lower = scheme.to_ascii_lowercase();
    let base = lower.split('+').next().unwrap_or("");
    matches!(
        base,
        "http"
            | "https"
            | "ws"
            | "wss"
            | "grpc"
            | "grpcs"
            | "tcp"
            | "udp"
            | "amqp"
            | "amqps"
            | "mqtt"
            | "mqtts"
            | "kafka"
            | "nats"
            | "smtp"
            | "smtps"
            | "ldap"
            | "ldaps"
            | "elasticsearch"
            | "opensearch"
    ) || common::url_family(scheme).is_some()
}

fn split_address(token: &str) -> Option<(&str, bool)> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if token.starts_with('[') {
        let close = token.find(']')?;
        let host = &token[1..close];
        let rest = &token[close + 1..];
        if rest.is_empty() {
            return Some((host, false));
        }
        let port = rest.strip_prefix(':')?;
        return port
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .map(|_| (host, true));
    }
    if token == "::1" {
        return Some((token, false));
    }
    if let Some((host, _)) = common::bare_host_port(token) {
        return Some((host, true));
    }
    Some((token, false))
}

/// Extract only values that describe network destinations.
pub(crate) fn extract<'a>(key: &str, value: &'a str) -> Vec<Reference<'a>> {
    let mut refs = Vec::new();
    let mut segments = Vec::new();
    let mut cursor = 0;
    for (start, end) in crate::topology::url_spans(value) {
        if start >= cursor {
            segments.push(&value[cursor..start]);
        }
        let raw = &value[start..end];
        cursor = end;
        let Some((scheme, rest)) = raw.split_once("://") else {
            continue;
        };
        if !network_scheme(scheme) {
            continue;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let hosts = authority
            .rsplit_once('@')
            .map_or(authority, |(_, hosts)| hosts);
        for host in hosts.split(',') {
            if let Some((host, _)) = split_address(host)
                && !host.is_empty()
            {
                refs.push(Reference {
                    host,
                    kind: ReferenceKind::Url,
                    scheme: Some(scheme),
                });
            }
        }
    }
    if cursor <= value.len() {
        segments.push(&value[cursor..]);
    }

    let network_key = is_network_key(key);
    if common::is_non_network_key(key) && !network_key {
        return refs;
    }
    for segment in segments {
        for token in segment.split(|c: char| {
            c.is_whitespace() || matches!(c, ',' | ';' | '|' | '"' | '\'' | '(' | ')' | '{' | '}')
        }) {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            let Some((host, has_port)) = split_address(token) else {
                continue;
            };
            if has_port {
                refs.push(Reference {
                    host,
                    kind: ReferenceKind::HostPort,
                    scheme: None,
                });
            } else if network_key || common::is_loopback(host) && token == value.trim() {
                refs.push(Reference {
                    host,
                    kind: ReferenceKind::Host,
                    scheme: None,
                });
            }
        }
    }
    refs
}

/// Find another project service or datastore named by a host.
pub(crate) fn known<'a>(ir: &'a ProjectIR, unit: &ComputeUnit, host: &str) -> Option<&'a str> {
    if host.eq_ignore_ascii_case(&unit.name) {
        return None;
    }
    let mut names = ir
        .compute
        .iter()
        .map(|item| item.name.as_str())
        .chain(ir.datastores.iter().map(|item| item.name.as_str()));
    names.find(|name| *name == host).or_else(|| {
        ir.compute
            .iter()
            .map(|item| item.name.as_str())
            .chain(ir.datastores.iter().map(|item| item.name.as_str()))
            .find(|name| name.eq_ignore_ascii_case(host))
    })
}

/// A single-label hostname that does not identify any service in the project.
pub(crate) fn unknown_internal(
    ir: &ProjectIR,
    unit: &ComputeUnit,
    reference: &Reference<'_>,
) -> bool {
    let host = reference.host;
    if host.is_empty()
        || host.eq_ignore_ascii_case(&unit.name)
        || common::is_loopback(host)
        || host.contains([
            '.', ':', '[', ']', '$', '{', '}', '/', '\\', '@', '%', '*', '\0',
        ])
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        || host.chars().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    !ir.compute.iter().any(|c| c.name.eq_ignore_ascii_case(host))
        && !ir
            .datastores
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(host))
}

pub(crate) fn loopback_message(unit: &ComputeUnit, key: &str) -> String {
    format!(
        "{}: environment variable {} refers to a loopback address; replace it with the deployed endpoint unless the connection is intended to stay within the same container",
        quote(&unit.name),
        quote(key)
    )
}

pub(crate) fn unknown_message(unit: &ComputeUnit, key: &str, secret: bool, host: &str) -> String {
    if secret {
        format!(
            "{}: secret {} refers to a host that is not a service or datastore in this project; supply the deployed connection or restore the missing service",
            quote(&unit.name),
            quote(key)
        )
    } else {
        format!(
            "{}: environment variable {} refers to unknown internal host {}; restore the missing service or configure the deployed endpoint",
            quote(&unit.name),
            quote(key),
            quote(host)
        )
    }
}

/// Whether an unknown host should be reported for this variable.
/// Generic HOST and HOSTNAME variables usually configure the local listener.
pub(crate) fn report_unknown(key: &str, reference: &Reference<'_>) -> bool {
    let upper = key.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "HOST" | "HOSTNAME" | "BIND_HOST" | "LISTEN_HOST"
    ) && reference.kind != ReferenceKind::Url
    {
        return false;
    }
    match reference.kind {
        ReferenceKind::Url => true,
        ReferenceKind::Host | ReferenceKind::HostPort => is_network_key(key),
    }
}

/// Convert a generated HCL string into text suitable for inspecting remaining hosts.
/// Terraform interpolations are replaced with a marker that cannot name a service.
pub(crate) fn hcl_text(hcl: &str) -> Option<String> {
    let inner = hcl.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' && chars.peek() == Some(&'{') {
            chars.next();
            let mut depth = 1;
            for next in chars.by_ref() {
                match next {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            out.push('\0');
        } else if c == '\\' {
            if let Some(next) = chars.next() {
                match next {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

pub(crate) enum Rendered {
    Text(String),
    /// A generated expression that does not retain the original address.
    Generated,
    /// The operator must supply this value.
    Manual,
}

/// Diagnose loopback addresses, unknown internal hosts, and unresolved service references.
pub(crate) fn issues(
    ir: &ProjectIR,
    unit: &ComputeUnit,
    key: &str,
    value: &str,
    secret: bool,
    rendered: &Rendered,
) -> Vec<String> {
    let remaining = match rendered {
        Rendered::Text(text) => Some(extract(key, text)),
        Rendered::Generated => Some(Vec::new()),
        Rendered::Manual => None,
    };
    let mut messages: Vec<String> = Vec::new();
    let mut push = |message: String| {
        if !messages.contains(&message) {
            messages.push(message);
        }
    };
    for reference in extract(key, value) {
        let unresolved = remaining
            .as_ref()
            .is_none_or(|items| items.iter().any(|item| item.host == reference.host));
        if !unresolved {
            continue;
        }
        if common::is_loopback(reference.host) {
            push(loopback_message(unit, key));
        } else if let Some(name) = known(ir, unit, reference.host) {
            if secret {
                push(format!(
                    "{}: secret {} refers to Compose service {}; supply the deployed connection value",
                    quote(&unit.name),
                    quote(key),
                    quote(name)
                ));
            } else {
                push(format!(
                    "{}: environment variable {} still refers to Compose service {}; verify or replace this reference before applying",
                    quote(&unit.name),
                    quote(key),
                    quote(name)
                ));
            }
        } else if unknown_internal(ir, unit, &reference) && report_unknown(key, &reference) {
            push(unknown_message(unit, key, secret, reference.host));
        }
    }
    messages
}
