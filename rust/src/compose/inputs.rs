use super::*;
use crate::ir::SecretMount;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct EnvFile {
    pub path: String,
    pub required: bool,
    pub raw: bool,
}

fn q(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(crate) fn valid_secret_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() > 1
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path[1..]
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub(super) fn parse_env_files(
    path: &[String],
    mapping: &Mapping,
    issues: &mut Vec<Issue>,
) -> Vec<EnvFile> {
    let Some(value) = mapping.get("env_file") else {
        return Vec::new();
    };
    let field = child(path, "env_file");
    let items: Vec<&Value> = match value {
        Value::String(_) => vec![value],
        Value::Sequence(items) => items.iter().collect(),
        _ => {
            issues.push(Issue::new(
                &field,
                "Invalid input: expected string or array of environment files",
            ));
            return Vec::new();
        }
    };
    let mut result = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = if matches!(value, Value::Sequence(_)) {
            child(&field, &index.to_string())
        } else {
            field.clone()
        };
        let mut file = EnvFile {
            required: true,
            ..Default::default()
        };
        match item {
            Value::String(text) if !text.is_empty() => file.path = text.clone(),
            Value::Mapping(map) => {
                match map.get("path") {
                    Some(Value::String(text)) if !text.is_empty() => file.path = text.clone(),
                    _ => issues.push(Issue::new(
                        &child(&item_path, "path"),
                        "expected a nonempty environment file path",
                    )),
                }
                if let Some(required) = map.get("required") {
                    match required {
                        Value::Bool(required) => file.required = *required,
                        _ => issues.push(Issue::new(
                            &child(&item_path, "required"),
                            "expected a boolean",
                        )),
                    }
                }
                if let Some(format) = map.get("format") {
                    match format.as_str() {
                        Some("raw") => file.raw = true,
                        Some("") => {}
                        _ => issues.push(Issue::new(
                            &child(&item_path, "format"),
                            "expected format \"raw\" or an empty format",
                        )),
                    }
                }
                for key in map.keys() {
                    if !matches!(key.as_str(), Some("path" | "required" | "format")) {
                        issues.push(Issue::new(
                            &item_path,
                            "unknown environment file option; expected path, required, or format",
                        ));
                    }
                }
            }
            _ => issues.push(Issue::new(
                &item_path,
                "expected a nonempty environment file path or an object",
            )),
        }
        if !file.path.is_empty() {
            result.push(file);
        }
    }
    result
}

pub(super) fn parse_service_secrets(
    path: &[String],
    mapping: &Mapping,
    issues: &mut Vec<Issue>,
) -> Vec<SecretMount> {
    let Some(value) = mapping.get("secrets") else {
        return Vec::new();
    };
    let field = child(path, "secrets");
    let Value::Sequence(items) = value else {
        issues.push(Issue::new(
            &field,
            "Invalid input: expected array of secrets",
        ));
        return Vec::new();
    };
    let mut mounts: Vec<SecretMount> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = child(&field, &index.to_string());
        let (source, target) = match item {
            Value::String(source) => (Some(source.as_str()), None),
            Value::Mapping(map) => {
                let source = map.get("source").and_then(Value::as_str);
                let target = match map.get("target") {
                    None => None,
                    Some(Value::String(target)) if !target.is_empty() => Some(target.as_str()),
                    Some(_) => {
                        issues.push(Issue::new(
                            &child(&item_path, "target"),
                            "expected a nonempty secret target",
                        ));
                        continue;
                    }
                };
                for key in map.keys() {
                    if !matches!(
                        key.as_str(),
                        Some("source" | "target" | "uid" | "gid" | "mode")
                    ) {
                        issues.push(Issue::new(&item_path, "unknown secret mount option"));
                    }
                }
                (source, target)
            }
            _ => (None, None),
        };
        let Some(source) = source.filter(|s| !s.is_empty()) else {
            issues.push(Issue::new(
                &item_path,
                "expected a secret name or an object with a source",
            ));
            continue;
        };
        let target = match target.unwrap_or(source) {
            target if target.starts_with('/') => target.to_string(),
            target => format!("/run/secrets/{target}"),
        };
        if !valid_secret_path(&target) {
            issues.push(Issue::new(
                &item_path,
                "secret target must identify a file using a valid container path",
            ));
            continue;
        }
        if let Some(existing) = mounts.iter().find(|m| m.target == target) {
            if existing.source != source {
                issues.push(Issue::new(
                    &item_path,
                    "multiple secrets are mounted at the same target",
                ));
            }
            continue;
        }
        mounts.push(SecretMount {
            source: source.to_string(),
            target,
        });
    }
    mounts
}

pub(super) fn declared_secrets(root: &Value, issues: &mut Vec<Issue>) -> IndexSet<String> {
    let mut declared = IndexSet::new();
    let Some(value) = root.get("secrets") else {
        return declared;
    };
    let path = vec!["secrets".to_string()];
    let Value::Mapping(map) = value else {
        issues.push(Issue::new(
            &path,
            "Invalid input: expected record of secrets",
        ));
        return declared;
    };
    for (key, definition) in map {
        let Some(name) = key_to_string(key).filter(|s| !s.is_empty()) else {
            issues.push(Issue::new(&path, "Invalid secret name"));
            continue;
        };
        if !matches!(definition, Value::Mapping(_)) {
            issues.push(Issue::new(
                &child(&path, &name),
                "Invalid input: expected secret definition object",
            ));
        }
        declared.insert(name);
    }
    declared
}

/// Read a regular UTF-8 file, refusing devices and excessively large inputs.
pub(super) fn read_local_file(path: &Path) -> std::io::Result<String> {
    const LIMIT: u64 = 10 * 1024 * 1024;
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut content = String::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut content)?;
    if content.len() as u64 > LIMIT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "file is too large",
        ));
    }
    Ok(content)
}

pub(super) fn resolve_path(base: &Path, path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    base.join(path)
}

#[derive(Debug, Clone)]
pub(super) struct EnvEntry {
    pub key: String,
    pub value: Option<String>,
    /// Single-quoted and raw values are literal.
    pub literal: bool,
}

pub(super) fn parse_dotenv(content: &str, raw: bool) -> Result<Vec<EnvEntry>, usize> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let lines: Vec<&str> = content.lines().collect();
    let mut entries = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line_number = index + 1;
        let line = lines[index].trim();
        index += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = if raw {
            line
        } else {
            line.strip_prefix("export ")
                .map(str::trim_start)
                .unwrap_or(line)
        };
        let Some((key, value)) = line.split_once('=') else {
            if raw || line.is_empty() || line.chars().any(|c| c.is_whitespace() || c == '\0') {
                return Err(line_number);
            }
            entries.push(EnvEntry {
                key: line.to_string(),
                value: None,
                literal: false,
            });
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || key
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '=')
        {
            return Err(line_number);
        }
        if raw {
            entries.push(EnvEntry {
                key: key.to_string(),
                value: Some(value.to_string()),
                literal: true,
            });
            continue;
        }
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (parsed, literal) = if let Some(quote) = quote {
            let mut buffer = value[1..].to_string();
            loop {
                if let Some(end) = closing_quote(&buffer, quote) {
                    let remainder = buffer[end + 1..].trim();
                    if !remainder.is_empty() && !remainder.starts_with('#') {
                        return Err(line_number);
                    }
                    let inner = &buffer[..end];
                    let parsed = if quote == '"' {
                        unescape_double(inner)
                    } else {
                        inner.replace("\\'", "'")
                    };
                    break (parsed, quote == '\'');
                }
                if index >= lines.len() {
                    return Err(line_number);
                }
                buffer.push('\n');
                buffer.push_str(lines[index]);
                index += 1;
            }
        } else {
            let mut end = value.len();
            for (i, c) in value.char_indices() {
                if c == '#' && (i == 0 || value[..i].ends_with(char::is_whitespace)) {
                    end = i;
                    break;
                }
            }
            (value[..end].trim_end().to_string(), false)
        };
        if parsed.contains('\0') {
            return Err(line_number);
        }
        entries.push(EnvEntry {
            key: key.to_string(),
            value: Some(parsed),
            literal,
        });
    }
    Ok(entries)
}

fn closing_quote(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if c == quote && !escaped {
            return Some(i);
        }
        if c == '\\' {
            escaped = !escaped;
        } else {
            escaped = false;
        }
    }
    None
}

fn unescape_double(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('$') => out.push_str("$$"),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Load environment files into each service. Explicit service environment wins.
pub(super) fn load_env_files(
    compose: &mut ComposeFile,
    base: Option<&Path>,
    interpolator: &mut interpolate::Interpolator,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), Vec<Diagnostic>> {
    let mut errors = Vec::new();
    for (name, service) in &mut compose.services {
        if !service.profiles.is_empty() || service.env_files.is_empty() {
            continue;
        }
        let mut merged: IndexMap<String, String> = IndexMap::new();
        let mut sensitive_keys: IndexSet<String> = IndexSet::new();
        for file in std::mem::take(&mut service.env_files) {
            let label = format!("service {}: env_file {}", q(name), q(&file.path));
            let Some(base) = base else {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!("{label} was not transferred; provide the Compose file path or define these variables in environment"),
                ));
                continue;
            };
            let path = resolve_path(base, &file.path);
            let content = match read_local_file(&path) {
                Ok(content) => content,
                Err(error) if !file.required && error.kind() == std::io::ErrorKind::NotFound => {
                    continue;
                }
                Err(_) => {
                    diagnostics.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Normalize,
                        format!("{label} could not be read and was not transferred; make the file available or define these variables in environment"),
                    ));
                    continue;
                }
            };
            let entries = match parse_dotenv(&content, file.raw) {
                Ok(entries) => entries,
                Err(line) => {
                    errors.push(Diagnostic::error(
                        DiagnosticStage::Normalize,
                        format!("{label}: invalid environment file syntax at line {line}"),
                    ));
                    continue;
                }
            };
            for entry in entries {
                match entry.value {
                    Some(value) => {
                        let (value, sensitive) = if !entry.literal && value.contains('$') {
                            let location = format!("{label}: variable {}", q(&entry.key));
                            let overridden = service.environment.contains_key(&entry.key);
                            interpolator.env_file_value(
                                &value,
                                &merged,
                                &sensitive_keys,
                                &location,
                                overridden,
                            )
                        } else {
                            (value, false)
                        };
                        if sensitive {
                            sensitive_keys.insert(entry.key.clone());
                        } else {
                            sensitive_keys.shift_remove(&entry.key);
                        }
                        merged.insert(entry.key, value);
                    }
                    None if interpolator.lookup(&entry.key).is_some() => {
                        let value = interpolator.lookup(&entry.key).unwrap_or_default();
                        if crate::secret_detection::credential_name(&entry.key)
                            || crate::secret_detection::contains_credentials(&value)
                        {
                            sensitive_keys.insert(entry.key.clone());
                        } else {
                            sensitive_keys.shift_remove(&entry.key);
                        }
                        merged.insert(entry.key, value);
                    }
                    None => {
                        diagnostics.push(Diagnostic::manual_requirement(
                            DiagnosticStage::Normalize,
                            format!(
                                "{label}: variable {} has no value and was not transferred; define its value in environment",
                                q(&entry.key)
                            ),
                        ));
                    }
                }
            }
        }
        for key in sensitive_keys {
            if !service.environment.contains_key(&key) {
                interpolator.secret_environment.insert((name.clone(), key));
            }
        }
        for (key, value) in std::mem::take(&mut service.environment) {
            merged.insert(key, value);
        }
        service.environment = reorder_js_keys(merged);
    }
    errors.append(&mut interpolator.errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validate secret references and retain only mounts not already represented
/// by an existing *_FILE environment variable.
pub(super) fn prepare_secrets(
    compose: &mut ComposeFile,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<(), Vec<Diagnostic>> {
    let mut errors = Vec::new();
    for (name, service) in &mut compose.services {
        if !service.profiles.is_empty() {
            continue;
        }
        for mount in &service.secret_mounts {
            if !compose.secrets.contains(&mount.source) {
                errors.push(Diagnostic::error(
                    DiagnosticStage::Normalize,
                    format!(
                        "service {}: secret {} is not declared in top-level secrets",
                        q(name),
                        q(&mount.source)
                    ),
                ));
            }
        }
        let mut mapped = IndexSet::new();
        for (key, value) in &service.environment {
            if crate::topology::secret_file_base(key, value).is_none() {
                continue;
            }
            let path = value.trim();
            if let Some(mount) = service.secret_mounts.iter().find(|m| m.target == path) {
                mapped.insert(mount.target.clone());
                continue;
            }
            let file = crate::topology::secret_file_name(path).unwrap_or("");
            if !compose.secrets.contains(file) {
                // Earlier versions accepted *_FILE contracts without Compose
                // secret declarations. Preserve delivery while reporting it.
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "service {}: environment variable {} refers to an undefined Compose secret; declare the secret and grant it to the service",
                        q(name),
                        q(key)
                    ),
                ));
            } else {
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "service {}: environment variable {} refers to secret {} at {}, but the service does not mount that secret at this path; add the secret mount or correct the path",
                        q(name),
                        q(key),
                        q(file),
                        q(path)
                    ),
                ));
            }
        }
        service
            .secret_mounts
            .retain(|mount| !mapped.contains(&mount.target));

        let datastore = service
            .image
            .as_deref()
            .is_some_and(|image| datastore_engine(image).is_some());
        if datastore {
            for mount in std::mem::take(&mut service.secret_mounts) {
                // Discarded datastore commands already produce a manual
                // requirement. Avoid repeating it for secrets used only there.
                let used_by_command = [&service.command, &service.entrypoint]
                    .into_iter()
                    .flatten()
                    .any(|argv| match argv {
                        Argv::String(text) => text.contains(&mount.target),
                        Argv::Array(items) => items.iter().any(|text| text.contains(&mount.target)),
                    });
                if used_by_command {
                    continue;
                }
                diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    format!(
                        "datastore {}: secret {} mounted at {} is not transferred to the managed datastore; configure the equivalent managed setting",
                        q(name),
                        q(&mount.source),
                        q(&mount.target)
                    ),
                ));
            }
        } else if service.custom_secret_permissions {
            diagnostics.push(Diagnostic::manual_requirement(
                DiagnosticStage::Normalize,
                format!(
                    "service {}: custom secret uid, gid, or mode settings are not transferred; verify that the container user can read the delivered secrets",
                    q(name)
                ),
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
