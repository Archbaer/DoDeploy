use crate::ir::{Diagnostic, DiagnosticStage, ProjectIR};

pub(crate) fn is_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if [
        "PASS",
        "SECRET",
        "TOKEN",
        "KEY",
        "URL",
        "CRED",
        "DSN",
        "PWD",
        "CONNECTION_STRING",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
    {
        return true;
    }
    upper == "URI" || upper.ends_with("_URI")
}

pub(crate) fn is_secret_env(key: &str, value: &str) -> bool {
    is_secret_key(key)
        || crate::topology::secret_file_base(key, value).is_some()
        || contains_credentials(value)
}

/// Names that denote a credential value, as opposed to a path or a setting
/// about credentials such as `password_file` or `token_type`.
pub(crate) fn credential_name(name: &str) -> bool {
    let mut normalized = String::with_capacity(name.len());
    let mut previous_lower = false;
    for ch in name.chars() {
        if ch.is_ascii_uppercase() && previous_lower {
            normalized.push('_');
        }
        previous_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        match ch {
            '-' | '.' => normalized.push('_'),
            _ => normalized.push(ch.to_ascii_lowercase()),
        }
    }
    let name = normalized.trim_matches('_');
    if matches!(
        name,
        "pass"
            | "passwd"
            | "password"
            | "pwd"
            | "secret"
            | "token"
            | "apikey"
            | "api_key"
            | "authorization"
            | "proxy_authorization"
            | "credential"
            | "credentials"
            | "requirepass"
            | "masterauth"
            | "sslpassword"
            | "accountkey"
            | "sharedaccesskey"
            | "accesskey"
            | "secretkey"
            | "privatekey"
            | "clientsecret"
            | "accesstoken"
            | "authtoken"
            | "auth_token"
            | "cookie"
            | "set_cookie"
            | "sig"
            | "signature"
    ) {
        return true;
    }
    [
        "_password",
        "_passwd",
        "_pwd",
        "_pass",
        "_secret",
        "_token",
        "_api_key",
        "_apikey",
        "_access_key",
        "_private_key",
        "_secret_key",
        "_credentials",
        "_credential",
        "_account_key",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(a), Some(b)) = (
                char::from(bytes[i + 1]).to_digit(16),
                char::from(bytes[i + 2]).to_digit(16),
            )
        {
            out.push((a * 16 + b) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn trim_value(value: &str) -> &str {
    value
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '\\'))
        .trim()
}

/// A shell expression that obtains a credential at runtime.
fn runtime_reference(value: &str) -> bool {
    let value = trim_value(value);
    let value = if value.starts_with("${") && value.ends_with('}') {
        value
    } else {
        value.trim_end_matches([';', ','])
    };
    let value = trim_value(value);
    let value = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .unwrap_or(value);
    if let Some(inner) = value
        .strip_prefix("$(cat ")
        .and_then(|v| v.strip_suffix(')'))
    {
        let path = trim_value(inner);
        return !path.is_empty() && !path.chars().any(char::is_whitespace);
    }
    if let Some(inner) = value.strip_prefix("${").and_then(|v| v.strip_suffix('}')) {
        return !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    if let Some(inner) = value.strip_prefix('$') {
        return !inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    }
    false
}

fn literal_credential(value: &str, allow_runtime: bool) -> bool {
    let value = trim_value(value);
    if value.is_empty() {
        return false;
    }
    !(allow_runtime && runtime_reference(value))
}

fn url_credentials(value: &str, allow_runtime: bool) -> bool {
    let mut offset = 0;
    while let Some(index) = value[offset..].find("://") {
        let marker = offset + index;
        let start = marker + 3;
        offset = start;
        if marker == 0 {
            continue;
        }
        let previous = value[..marker].chars().next_back().unwrap();
        if !(previous.is_ascii_alphanumeric() || matches!(previous, '+' | '-' | '.')) {
            continue;
        }
        let tail = &value[start..];
        let mut end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>'))
            .unwrap_or(tail.len());
        // Keep comma-separated URLs independent.
        if let Some(next) = tail[..end].find("://") {
            let mut boundary = next;
            while boundary > 0 {
                let b = tail.as_bytes()[boundary - 1];
                if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.') {
                    boundary -= 1;
                } else {
                    break;
                }
            }
            if boundary > 0 && matches!(tail.as_bytes()[boundary - 1], b',' | b';' | b'|' | b' ') {
                end = boundary - 1;
            } else {
                // A password itself may contain "://"; inspect the whole token.
            }
        }
        let token = &tail[..end];
        let authority_end = token.find(['/', '?', '#']).unwrap_or(token.len());
        let authority = &token[..authority_end];

        if let Some((userinfo, _)) = authority.rsplit_once('@') {
            if let Some((_, password)) = userinfo.split_once(':')
                && literal_credential(password, allow_runtime)
            {
                return true;
            }
            continue;
        }

        // Unencoded delimiters in a password can terminate the authority early.
        // If the beginning resembles user:password and an @ follows, protect it.
        if authority.starts_with('[') {
            continue;
        }
        if let Some((user, _)) = authority.split_once(':') {
            let user_like = !user.contains(['=', ',', ';', '[', ']', '{', '}']);
            if user_like && let Some(at) = token.rfind('@') {
                let candidate = &token[user.len() + 1..at];
                let after = &token[at + 1..];
                let port = authority.split_once(':').map(|(_, p)| p).unwrap_or("");
                let normal_port = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
                if normal_port {
                    let query_or_fragment = token[..at].contains(['?', '#']);
                    let profile_path = token[..at].ends_with('/');
                    if query_or_fragment || after.is_empty() || profile_path {
                        continue;
                    }
                }
                if literal_credential(candidate, allow_runtime) {
                    return true;
                }
            }
        }
    }
    false
}

fn identifier_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '%')
}

/// Find credential assignments in query strings, libpq/JDBC/ODBC strings,
/// JSON-like text, and YAML. This also covers malformed structured values.
fn assignment_credentials(value: &str, allow_runtime: bool) -> bool {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    for (position, &(index, ch)) in chars.iter().enumerate() {
        if ch != '=' && ch != ':' {
            continue;
        }
        // Skip URL scheme separators.
        if ch == ':' && value[index + 1..].starts_with("//") {
            continue;
        }
        let mut left = position;
        while left > 0 && chars[left - 1].1.is_whitespace() {
            left -= 1;
        }
        let mut quoted = false;
        while left > 0 && matches!(chars[left - 1].1, '"' | '\'' | '\\') {
            quoted = true;
            left -= 1;
        }
        let key_end = if left == chars.len() {
            value.len()
        } else {
            chars[left].0
        };
        let mut key_start_pos = left;
        while key_start_pos > 0 && identifier_char(chars[key_start_pos - 1].1) {
            key_start_pos -= 1;
        }
        if key_start_pos == left {
            continue;
        }
        let key = &value[chars[key_start_pos].0..key_end];
        let key = decode(key);
        if !credential_name(&key) {
            continue;
        }

        let rest = &value[index + 1..];
        let rest = rest.trim_start_matches([' ', '\t']);
        if ch == ':' {
            // Colon notation is common in prose and host:port pairs. Require
            // structured quoting, a YAML/header boundary, or an HTTP header.
            let before = &value[..chars[key_start_pos].0];
            let line_prefix = before.rsplit('\n').next().unwrap_or("");
            let boundary = line_prefix.trim().trim_start_matches('-').trim().is_empty();
            let structured = quoted
                || boundary
                || line_prefix.trim_end().ends_with(['{', ',', '['])
                || matches!(
                    key.to_ascii_lowercase().as_str(),
                    "authorization" | "proxy-authorization"
                );
            if !structured {
                continue;
            }
            if !rest.is_empty()
                && !quoted
                && !value[index + 1..].starts_with(char::is_whitespace)
                && !rest.starts_with(['"', '\''])
            {
                continue;
            }
        }

        let extracted = extract_value(rest, ch, &key);
        if ch == ':' {
            let lower = extracted.trim().to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "null" | "~" | "false" | "true" | "{}" | "[]"
            ) {
                continue;
            }
        }
        if literal_credential(extracted, allow_runtime) {
            return true;
        }
    }
    false
}

fn extract_value<'a>(rest: &'a str, separator: char, key: &str) -> &'a str {
    let rest = rest.trim_start_matches('\\');
    if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let inner = &rest[1..];
        let mut escaped = false;
        for (i, c) in inner.char_indices() {
            if c == quote && !escaped {
                return &inner[..i];
            }
            escaped = c == '\\' && !escaped;
        }
        return inner;
    }
    for (prefix, close) in [("$(", ')'), ("${", '}')] {
        if rest.starts_with(prefix)
            && let Some(end) = rest.find(close)
        {
            let suffix = rest[end + 1..]
                .find(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\''))
                .map_or(rest.len(), |index| end + 1 + index);
            return &rest[..suffix];
        }
    }
    let header = separator == ':'
        && matches!(
            key.to_ascii_lowercase().as_str(),
            "authorization" | "proxy-authorization" | "cookie"
        );
    let end = rest
        .find(|c: char| {
            if header {
                matches!(c, '\n' | '\r' | '"' | '\'' | '}' | ',')
            } else if separator == ':' {
                matches!(c, '\n' | '\r' | '"' | '\'' | '}' | ',' | ']')
            } else {
                c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"' | '\'' | '}' | ']' | '#')
            }
        })
        .unwrap_or(rest.len());
    rest[..end].trim()
}

fn structured_credentials(value: &yaml_serde::Value, depth: usize) -> bool {
    if depth > 32 {
        return true;
    }
    match value {
        yaml_serde::Value::Mapping(map) => map.iter().any(|(key, child)| {
            let key = key.as_str().unwrap_or("");
            if credential_name(key) {
                match child {
                    yaml_serde::Value::Null => false,
                    yaml_serde::Value::Bool(_) => false,
                    yaml_serde::Value::String(text) => !text.is_empty(),
                    yaml_serde::Value::Sequence(items) => !items.is_empty(),
                    yaml_serde::Value::Mapping(items) => !items.is_empty(),
                    _ => true,
                }
            } else {
                structured_credentials(child, depth + 1)
            }
        }),
        yaml_serde::Value::Sequence(items) => items
            .iter()
            .any(|item| structured_credentials(item, depth + 1)),
        yaml_serde::Value::String(text) => detect(text, depth + 1, false),
        yaml_serde::Value::Tagged(tagged) => structured_credentials(&tagged.value, depth + 1),
        _ => false,
    }
}

fn private_key(value: &str) -> bool {
    value.contains("-----BEGIN ") && value.contains("PRIVATE KEY-----")
}

fn bearer_credentials(value: &str, allow_runtime: bool) -> bool {
    let words: Vec<&str> = value.split_whitespace().collect();
    words.windows(2).any(|pair| {
        let scheme = pair[0].trim_matches(|c: char| matches!(c, '"' | '\''));
        if !scheme.eq_ignore_ascii_case("bearer") {
            return false;
        }
        literal_credential(pair[1], allow_runtime)
    })
}

fn detect(value: &str, depth: usize, allow_runtime: bool) -> bool {
    if depth > 32 {
        return true;
    }
    if private_key(value)
        || url_credentials(value, allow_runtime)
        || assignment_credentials(value, allow_runtime)
        || bearer_credentials(value, allow_runtime)
    {
        return true;
    }
    let trimmed = value.trim();
    let structured = (trimmed.starts_with('{') || trimmed.starts_with('['))
        || (trimmed.contains('\n') && trimmed.contains(':'));
    if structured
        && let Ok(parsed) = yaml_serde::from_str::<yaml_serde::Value>(trimmed)
        && matches!(
            parsed,
            yaml_serde::Value::Mapping(_) | yaml_serde::Value::Sequence(_)
        )
    {
        // Nested scalar strings are checked by structured_credentials.
        return !allow_runtime && structured_credentials(&parsed, depth + 1);
    }
    false
}

pub(crate) fn contains_credentials(value: &str) -> bool {
    detect(value, 0, false)
}

/// Split a shell-like string into words without executing or expanding it.
fn shell_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut active = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {
                if c == '\\'
                    && quote == Some('"')
                    && let Some(&next) = chars.peek()
                    && matches!(next, '"' | '\\')
                {
                    current.push(next);
                    chars.next();
                    continue;
                }
                current.push(c);
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                active = true;
            }
            None if c == '\\' => {
                active = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            None if c.is_whitespace() || matches!(c, ';' | '|' | '&') => {
                if active {
                    words.push(std::mem::take(&mut current));
                    active = false;
                }
            }
            None => {
                active = true;
                current.push(c);
            }
        }
    }
    if active {
        words.push(current);
    }
    words
}

fn flag_name(arg: &str) -> Option<&str> {
    let flag = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
    if flag.is_empty() {
        return None;
    }
    Some(flag)
}

pub(crate) fn command_contains_credentials(args: &[String]) -> bool {
    let mut words = Vec::new();
    for arg in args {
        // Preserve each original argument as well as splitting shell scripts.
        if private_key(arg) || url_credentials(arg, true) {
            return true;
        }
        let trimmed = arg.trim();
        if (trimmed.starts_with('{') || trimmed.starts_with('[')) && contains_credentials(trimmed) {
            return true;
        }
        if arg.chars().any(char::is_whitespace) {
            if assignment_credentials(arg, true) || bearer_credentials(arg, true) {
                return true;
            }
            words.extend(shell_words(arg));
        } else {
            words.push(arg.clone());
        }
    }

    let mysql = words.iter().any(|word| {
        let base = word.rsplit('/').next().unwrap_or(word);
        matches!(
            base,
            "mysql" | "mysqldump" | "mysqladmin" | "mariadb" | "mariadb-dump" | "mysqlimport"
        )
    });
    let curl = words
        .iter()
        .any(|word| matches!(word.rsplit('/').next().unwrap_or(word), "curl"));
    let redis = words
        .iter()
        .any(|word| word.rsplit('/').next().unwrap_or(word) == "redis-cli");

    for (i, word) in words.iter().enumerate() {
        let next = words.get(i + 1).map(String::as_str);
        if let Some((left, right)) = word.split_once('=') {
            let name = flag_name(left).unwrap_or(left);
            if credential_name(name) && literal_credential(right, true) {
                return true;
            }
        } else if let Some(name) = flag_name(word)
            && credential_name(name)
            && let Some(next) = next
            && literal_credential(next, true)
        {
            return true;
        }

        if mysql
            && let Some(password) = word.strip_prefix("-p")
            && !password.is_empty()
            && literal_credential(password, true)
        {
            return true;
        }
        if redis && word == "-a" && next.is_some_and(|v| literal_credential(v, true)) {
            return true;
        }
        if curl {
            let user = if matches!(word.as_str(), "-u" | "--user" | "--proxy-user" | "-U") {
                next
            } else {
                word.strip_prefix("--user=")
                    .or_else(|| word.strip_prefix("--proxy-user="))
            };
            if let Some((_, password)) = user.and_then(|u| u.split_once(':'))
                && literal_credential(password, true)
            {
                return true;
            }
        }
        if url_credentials(word, true) || assignment_credentials(word, true) || private_key(word) {
            return true;
        }
    }
    bearer_credentials(&words.join(" "), true)
}

/// Apply the same credential protection to Compose, specs, and interviews.
pub(crate) fn protect(ir: &mut ProjectIR, stage: DiagnosticStage) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for (index, unit) in ir.compute.iter_mut().enumerate() {
        for (key, value) in &unit.env {
            if is_secret_env(key, value) && !unit.secrets.contains(key) {
                unit.secrets.push(key.clone());
            }
        }
        let mut check = |field: &str, args: &[String]| {
            if command_contains_credentials(args) {
                diagnostics.push(Diagnostic::error(
                    stage,
                    format!(
                        "service {}: {field} contains credentials; move the credentials to a secret environment variable or secret file",
                        serde_json::to_string(&unit.name).unwrap_or_default()
                    ),
                ));
            }
        };
        if let Some(command) = &unit.command {
            check("command", command);
        }
        if let Some(entrypoint) = &unit.entrypoint {
            check("entrypoint", entrypoint);
        }
        if let Some(healthcheck) = &unit.healthcheck {
            check("healthcheck", &healthcheck.command);
        }
        if let (Some(entrypoint), Some(command)) = (&unit.entrypoint, &unit.command)
            && !command_contains_credentials(entrypoint)
            && !command_contains_credentials(command)
        {
            let combined: Vec<String> = entrypoint.iter().chain(command).cloned().collect();
            if command_contains_credentials(&combined) {
                diagnostics.push(Diagnostic::error(
                    stage,
                    format!(
                        "compute.{index}: entrypoint and command together contain credentials; move the credentials to a secret environment variable or secret file"
                    ),
                ));
            }
        }
        if let Some(image) = &unit.image
            && contains_credentials(image)
        {
            diagnostics.push(Diagnostic::error(
                stage,
                format!("compute.{index}.image: contains credentials; remove the credentials from the image reference"),
            ));
        }
    }
    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_credentials_in_connection_and_structured_values() {
        for value in [
            "postgres://orders:Synthetic@[2001:db8::1]:5432/orders",
            "host=ordersdb user=orders password=Synthetic",
            "host=ordersdb password = 'Synthetic value'",
            "jdbc:postgresql://ordersdb:5432/orders?user=orders&password=Synthetic",
            "jdbc:sqlserver://db;user=orders;password=Synthetic",
            "postgres://orders:Synthetic,comma@ordersdb:5432/orders",
            "postgres://orders:Synthetic/slash@ordersdb:5432/orders",
            "postgres://orders:Synthetic@[invalid",
            "{\"password\":\"Synthetic\"}",
            "{\"nested\":[{\"clientSecret\":\"Synthetic\"}]}",
            "{\"password\":\"Synthetic\"",
            "database:\n  password: Synthetic",
            "-----BEGIN PRIVATE KEY-----\nSynthetic\n-----END PRIVATE KEY-----",
        ] {
            assert!(contains_credentials(value), "{value}");
        }
    }

    #[test]
    fn leaves_noncredential_values_unchanged() {
        for value in [
            "info",
            "http://orders:3001,http://inventory:3002",
            "http://[2001:db8::1]:8080/health",
            "ssh://git@example.com/repo",
            "https://example.com/contact?email=user@example.com",
            "{\"password\":\"\",\"token\":null,\"password_file\":\"/run/secrets/db\"}",
            "password=",
            "token_type=bearer",
            "http://orders:3001/@profile",
        ] {
            assert!(!contains_credentials(value), "{value}");
        }
    }

    #[test]
    fn distinguishes_command_credentials_from_runtime_references() {
        let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for items in [
            vec!["server", "--password", "Synthetic"],
            vec!["server", "--token=Synthetic"],
            vec!["sh", "-c", "server --password 'Synthetic value'"],
            vec![
                "curl",
                "-H",
                "Authorization: Bearer Synthetic",
                "http://localhost",
            ],
            vec!["redis-server", "--requirepass", "Synthetic"],
            vec!["mysql", "-pSynthetic"],
            vec!["curl", "-u", "user:Synthetic", "http://localhost"],
        ] {
            assert!(command_contains_credentials(&args(&items)), "{items:?}");
        }
        for items in [
            vec!["node", "server.js"],
            vec!["server", "--password-file", "/run/secrets/password"],
            vec!["sh", "-c", "server --password \"$DB_PASSWORD\""],
            vec![
                "sh",
                "-c",
                "exec redis-server --requirepass \"$(cat /run/secrets/redis_password)\"",
            ],
            vec!["server", "--password=${PASSWORD}"],
            vec!["CMD", "curl", "-f", "http://localhost:8080/health"],
        ] {
            assert!(!command_contains_credentials(&args(&items)), "{items:?}");
        }
    }
}
