use indexmap::{IndexMap, IndexSet};

use crate::ir::ComputeUnit;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl<'a> {
    pub scheme: &'a str,
    pub username: Option<&'a str>,
    pub password: Option<&'a str>,
    pub host: &'a str,
    pub port: Option<u16>,
    pub path: &'a str,
    pub database: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceRef {
    pub service: String,
    pub port: Option<u16>,
}

pub fn parse_url(value: &str) -> Option<ParsedUrl<'_>> {
    parse_urls(value).into_iter().next()
}

pub fn parse_urls(value: &str) -> Vec<ParsedUrl<'_>> {
    let mut urls = Vec::new();
    let mut offset = 0;
    while let Some((start, end)) = find_url_span(value, offset) {
        if let Some(parsed) = parse_raw_url(&value[start..end]) {
            urls.push(parsed);
        }
        offset = end;
    }
    urls
}

pub(crate) fn parse_raw_url(raw: &str) -> Option<ParsedUrl<'_>> {
    let scheme_end = raw.find("://")?;
    let scheme = &raw[..scheme_end];
    let rest = &raw[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let (userinfo, host_port) = match authority.rfind('@') {
        Some(index) => (Some(&authority[..index]), &authority[index + 1..]),
        None => (None, authority),
    };
    let (username, password) = split_userinfo(userinfo);
    let (host, port) = split_host_port(host_port)?;
    let raw_path = &rest[authority_end..];
    let path_end = raw_path.find(['?', '#']).unwrap_or(raw_path.len());
    let path = &raw_path[..path_end];
    let database = path
        .strip_prefix('/')
        .and_then(|segment| segment.split('/').next())
        .filter(|segment| !segment.is_empty());
    Some(ParsedUrl {
        scheme,
        username,
        password,
        host,
        port,
        path,
        database,
    })
}

/// Locate every URL in a value, preserving the byte offsets of the original text.
pub(crate) fn url_spans(value: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut offset = 0;
    while let Some((start, end)) = find_url_span(value, offset) {
        spans.push((start, end));
        offset = end;
    }
    spans
}

fn find_url_span(value: &str, from: usize) -> Option<(usize, usize)> {
    let mut offset = from;
    while let Some(index) = value[offset..].find("://") {
        let marker = offset + index;
        let bytes = value.as_bytes();
        let mut start = marker;
        while start > 0
            && (bytes[start - 1].is_ascii_alphanumeric()
                || matches!(bytes[start - 1], b'+' | b'-' | b'.'))
        {
            start -= 1;
        }
        if start < marker {
            let tail = &value[marker + 3..];
            let mut bracket_depth = 0usize;
            let mut in_authority = true;
            let end = tail
                .char_indices()
                .find_map(|(relative, ch)| {
                    if in_authority
                        && ch == '['
                        && (relative == 0 || tail.as_bytes()[relative - 1] == b'@')
                    {
                        bracket_depth += 1;
                        return None;
                    }
                    if ch == ']' && bracket_depth > 0 {
                        bracket_depth -= 1;
                        return None;
                    }
                    let delimiter = ch.is_whitespace()
                        || matches!(
                            ch,
                            '"' | '\'' | '`' | '<' | '>' | ')' | ']' | '}' | ',' | ';' | '|'
                        );
                    if delimiter {
                        return Some(marker + 3 + relative);
                    }
                    if in_authority && matches!(ch, '/' | '?' | '#') {
                        in_authority = false;
                    }
                    None
                })
                .unwrap_or(value.len());
            return Some((start, end));
        }
        offset = marker + 3;
    }
    None
}

fn split_userinfo(userinfo: Option<&str>) -> (Option<&str>, Option<&str>) {
    match userinfo {
        None => (None, None),
        Some(text) => match text.split_once(':') {
            Some((user, pass)) => (non_empty(user), non_empty(pass)),
            None => (non_empty(text), None),
        },
    }
}

fn non_empty(value: &str) -> Option<&str> {
    if value.is_empty() { None } else { Some(value) }
}

fn split_host_port(host_port: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = host_port.strip_prefix('[') {
        let close = rest.find(']')?;
        let host = &host_port[..close + 2];
        let after = &host_port[close + 2..];
        let port = match after {
            "" => None,
            text => Some(
                text.strip_prefix(':')?
                    .parse::<u16>()
                    .ok()
                    .filter(|port| *port > 0)?,
            ),
        };
        return Some((host, port));
    }
    match host_port.rsplit_once(':') {
        Some((host, port)) if !host.contains('/') => {
            let parsed = port.parse::<u16>().ok().filter(|port| *port > 0)?;
            Some((host, Some(parsed)))
        }
        _ => Some((host_port, None)),
    }
}

pub fn service_refs(env: &IndexMap<String, String>, names: &[String]) -> Vec<ServiceRef> {
    let known: IndexSet<&str> = names.iter().map(String::as_str).collect();
    let mut seen = IndexSet::new();
    let mut refs = Vec::new();
    for value in env.values() {
        for parsed in parse_urls(value) {
            if !known.contains(parsed.host) {
                continue;
            }
            let reference = ServiceRef {
                service: parsed.host.to_string(),
                port: parsed.port,
            };
            if seen.insert(reference.clone()) {
                refs.push(reference);
            }
        }
    }
    refs
}

pub fn healthcheck_http_path(command: &[String]) -> Option<String> {
    for token in command {
        if let Some(parsed) = parse_url(token)
            && matches!(parsed.scheme, "http" | "https")
            && parsed.path.starts_with('/')
        {
            return Some(parsed.path.to_string());
        }
    }
    None
}

pub fn healthcheck_path(unit: &ComputeUnit) -> Option<String> {
    if let Some(healthcheck) = &unit.healthcheck
        && let Some(path) = healthcheck_http_path(&healthcheck.command)
    {
        return Some(path);
    }
    unit.env
        .get("HEALTHCHECK_PATH")
        .map(|value| value.trim())
        .filter(|value| value.starts_with('/'))
        .map(str::to_string)
}

pub fn secret_file_base<'a>(key: &'a str, value: &str) -> Option<&'a str> {
    let base = key.strip_suffix("_FILE")?;
    if base.is_empty() {
        return None;
    }
    if value.trim().starts_with("/run/secrets/") {
        Some(base)
    } else {
        None
    }
}

pub fn secret_file_name(value: &str) -> Option<&str> {
    value.trim().strip_prefix("/run/secrets/").and_then(|rest| {
        let name = rest.split('/').next().unwrap_or("");
        if name.is_empty() { None } else { Some(name) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_ports() {
        assert!(parse_url("http://api:0").is_none());
        assert_eq!(parse_url("http://api:8080").unwrap().port, Some(8080));
    }

    #[test]
    fn parses_urls_after_multibyte_text_without_panicking() {
        let parsed = parse_url("地址：http://orders:3001").unwrap();
        assert_eq!(parsed.host, "orders");
        assert_eq!(parsed.port, Some(3001));
    }

    #[test]
    fn parses_service_and_database_urls() {
        let api = parse_url("http://orders:3001/readyz?x=1").unwrap();
        assert_eq!(api.scheme, "http");
        assert_eq!(api.host, "orders");
        assert_eq!(api.port, Some(3001));
        assert_eq!(api.path, "/readyz");
        assert_eq!(api.database, Some("readyz"));

        let dsn = parse_url("postgres://orders:secret@orders-db:5432/orders").unwrap();
        assert_eq!(dsn.scheme, "postgres");
        assert_eq!(dsn.username, Some("orders"));
        assert_eq!(dsn.password, Some("secret"));
        assert_eq!(dsn.host, "orders-db");
        assert_eq!(dsn.port, Some(5432));
        assert_eq!(dsn.database, Some("orders"));

        let redis = parse_url("redis://cache:6379").unwrap();
        assert_eq!(redis.host, "cache");
        assert_eq!(redis.port, Some(6379));
        assert_eq!(redis.database, None);

        let wrapped = parse_url("connect to postgresql://user:pass@db:5432/app?ssl=1").unwrap();
        assert_eq!(wrapped.host, "db");
        assert_eq!(wrapped.database, Some("app"));
    }

    #[test]
    fn parses_comma_lists_and_trailing_punctuation() {
        let parsed = parse_url("postgres://app:pass@db:5432/app;").unwrap();
        assert_eq!(parsed.database, Some("app"));
        let env = IndexMap::from([(
            "UPSTREAM_URLS".to_string(),
            "http://orders:3001,http://inventory:3002".to_string(),
        )]);
        let names = vec!["orders".to_string(), "inventory".to_string()];
        assert_eq!(
            service_refs(&env, &names),
            vec![
                ServiceRef {
                    service: "orders".to_string(),
                    port: Some(3001),
                },
                ServiceRef {
                    service: "inventory".to_string(),
                    port: Some(3002),
                },
            ]
        );
        assert_eq!(
            healthcheck_http_path(&[
                "CMD-SHELL".to_string(),
                "curl -f http://localhost:8080/readyz;".to_string(),
            ]),
            Some("/readyz".to_string())
        );
    }

    #[test]
    fn extracts_service_refs_and_health_paths() {
        let env = IndexMap::from([
            ("ORDERS".to_string(), "http://orders:3001".to_string()),
            ("EXTERNAL".to_string(), "https://example.com".to_string()),
            ("DUP".to_string(), "http://orders:3001/x".to_string()),
        ]);
        let names = vec!["orders".to_string(), "inventory".to_string()];
        assert_eq!(
            service_refs(&env, &names),
            vec![ServiceRef {
                service: "orders".to_string(),
                port: Some(3001),
            }]
        );
        assert_eq!(
            healthcheck_http_path(&[
                "CMD-SHELL".to_string(),
                "wget -q -O /dev/null http://127.0.0.1:8080/readyz".to_string(),
            ]),
            Some("/readyz".to_string())
        );
        assert_eq!(
            healthcheck_http_path(&["CMD".to_string(), "true".to_string()]),
            None
        );
    }

    #[test]
    fn detects_secret_file_contracts() {
        assert_eq!(
            secret_file_base("DATABASE_DSN_FILE", "/run/secrets/database_dsn"),
            Some("DATABASE_DSN")
        );
        assert_eq!(
            secret_file_base("REDIS_DSN_FILE", "/run/secrets/redis_dsn"),
            Some("REDIS_DSN")
        );
        assert_eq!(secret_file_base("PLAIN_FILE", "/tmp/x"), None);
        assert_eq!(
            secret_file_name("/run/secrets/redis_dsn"),
            Some("redis_dsn")
        );
    }
}
