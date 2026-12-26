use super::*;
use std::path::Path;

pub(super) struct Interpolator {
    dotenv: IndexMap<String, String>,
    pub diagnostics: Vec<Diagnostic>,
    pub errors: Vec<Diagnostic>,
    pub secret_environment: IndexSet<(String, String)>,
    sensitive_sources: IndexSet<String>,
    local_sources: Option<(IndexSet<String>, IndexSet<String>)>,
    current_environment: Option<(String, String)>,
    current_command: Option<(String, String)>,
}

#[derive(Default)]
struct Expansion {
    text: String,
    unresolved: Vec<String>,
    sensitive: bool,
}

fn start_name(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

impl Interpolator {
    pub fn new(base: Option<&Path>, needed: bool) -> Result<Self, Vec<Diagnostic>> {
        let mut this = Self {
            dotenv: IndexMap::new(),
            diagnostics: Vec::new(),
            errors: Vec::new(),
            secret_environment: IndexSet::new(),
            sensitive_sources: IndexSet::new(),
            local_sources: None,
            current_environment: None,
            current_command: None,
        };
        if needed && let Some(base) = base {
            let path = base.join(".env");
            match inputs::read_local_file(&path) {
                Ok(content) => {
                    let entries = inputs::parse_dotenv(&content, false).map_err(|line| {
                        vec![Diagnostic::error(
                            DiagnosticStage::Parse,
                            format!("invalid .env syntax at line {line}"),
                        )]
                    })?;
                    for entry in entries {
                        if let Some(value) = entry.value {
                            let (value, expanded_sensitive) = if entry.literal {
                                (value, false)
                            } else {
                                let expanded = this.expand(&value, None, 0, ".env");
                                this.report(".env", &expanded);
                                (expanded.text, expanded.sensitive)
                            };
                            if expanded_sensitive {
                                this.sensitive_sources.insert(entry.key.clone());
                            } else {
                                this.sensitive_sources.shift_remove(&entry.key);
                            }
                            this.dotenv.insert(entry.key, value);
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    return Err(vec![Diagnostic::error(
                        DiagnosticStage::Parse,
                        "cannot read .env beside the Compose file",
                    )]);
                }
            }
        }
        Ok(this)
    }

    pub fn lookup(&self, name: &str) -> Option<String> {
        match std::env::var(name) {
            Ok(value) => Some(value),
            Err(_) => self.dotenv.get(name).cloned(),
        }
    }

    fn report(&mut self, path: &str, expanded: &Expansion) {
        let mut seen = IndexSet::new();
        for item in &expanded.unresolved {
            if seen.insert(item.clone()) {
                let message = if item.is_empty() {
                    format!(
                        "{path}: unresolved Compose interpolation expression; correct the expression or escape a literal dollar sign as $$"
                    )
                } else {
                    format!(
                        "{path}: unresolved Compose variable {item}; set it in the environment or in .env beside the Compose file, or provide a default"
                    )
                };
                self.diagnostics.push(Diagnostic::manual_requirement(
                    DiagnosticStage::Normalize,
                    message,
                ));
            }
        }
    }

    fn expand(
        &mut self,
        input: &str,
        local: Option<&IndexMap<String, String>>,
        depth: usize,
        path: &str,
    ) -> Expansion {
        let mut out = Expansion::default();
        if depth > 32 {
            self.errors.push(Diagnostic::error(
                DiagnosticStage::Parse,
                format!("{path}: Compose interpolation is nested too deeply"),
            ));
            out.text = input.to_string();
            return out;
        }
        let mut index = 0;
        while index < input.len() {
            let rest = &input[index..];
            let Some(relative) = rest.find('$') else {
                out.text.push_str(rest);
                break;
            };
            out.text.push_str(&rest[..relative]);
            index += relative;
            let rest = &input[index..];
            let after = &rest[1..];

            if after.starts_with('$') {
                out.text.push('$');
                index += 2;
                continue;
            }

            if let Some(braced) = after.strip_prefix('{') {
                let mut nesting = 1;
                let mut close = None;
                let bytes = braced.as_bytes();
                for (i, &b) in bytes.iter().enumerate() {
                    if b == b'{' && i > 0 && bytes[i - 1] == b'$' {
                        nesting += 1;
                    } else if b == b'}' {
                        nesting -= 1;
                        if nesting == 0 {
                            close = Some(i);
                            break;
                        }
                    }
                }
                let Some(close) = close else {
                    out.text.push_str(rest);
                    out.unresolved.push(String::new());
                    break;
                };
                let inner = &braced[..close];
                let original = &rest[..close + 3];
                index += close + 3;

                let name_end = inner
                    .char_indices()
                    .find(|(i, c)| {
                        if *i == 0 {
                            !start_name(*c)
                        } else {
                            !name_char(*c)
                        }
                    })
                    .map_or(inner.len(), |(i, _)| i);
                let name = &inner[..name_end];
                let suffix = &inner[name_end..];
                if name.is_empty() {
                    out.text.push_str(original);
                    out.unresolved.push(String::new());
                    continue;
                }
                let value = self.lookup_local(name, local);
                if suffix.is_empty() {
                    self.append_variable(&mut out, name, value, original);
                    continue;
                }
                let (operator, argument) = [":-", ":?", ":+", "-", "?", "+"]
                    .into_iter()
                    .find_map(|op| suffix.strip_prefix(op).map(|arg| (op, arg)))
                    .unwrap_or(("", ""));
                if operator.is_empty() {
                    out.text.push_str(original);
                    out.unresolved.push(String::new());
                    continue;
                }
                let present = value.is_some();
                let nonempty = value.as_deref().is_some_and(|v| !v.is_empty());
                let available = if operator.starts_with(':') {
                    nonempty
                } else {
                    present
                };
                match operator.trim_start_matches(':') {
                    "-" => {
                        if available {
                            self.append_variable(&mut out, name, value, original);
                        } else {
                            let nested = self.expand(argument, local, depth + 1, path);
                            merge(&mut out, nested);
                        }
                    }
                    "+" => {
                        if available {
                            let nested = self.expand(argument, local, depth + 1, path);
                            merge(&mut out, nested);
                        }
                    }
                    "?" => {
                        if available {
                            self.append_variable(&mut out, name, value, original);
                        } else {
                            self.errors.push(Diagnostic::error(
                                DiagnosticStage::Parse,
                                format!(
                                    "{path}: required Compose variable {name} is {}",
                                    if present { "empty" } else { "not set" }
                                ),
                            ));
                        }
                    }
                    _ => unreachable!(),
                }
                continue;
            }

            if after.chars().next().is_some_and(start_name) {
                let end = after
                    .char_indices()
                    .find(|(_, c)| !name_char(*c))
                    .map_or(after.len(), |(i, _)| i);
                let name = &after[..end];
                let value = self.lookup_local(name, local);
                self.append_variable(&mut out, name, value, &rest[..end + 1]);
                index += end + 1;
                continue;
            }

            // A dollar sign that does not begin a substitution remains literal.
            out.text.push('$');
            index += 1;
        }
        if out.text.len() > 1024 * 1024 {
            self.errors.push(Diagnostic::error(
                DiagnosticStage::Parse,
                format!("{path}: interpolated value is too large"),
            ));
        }
        out
    }

    fn lookup_local(&self, name: &str, local: Option<&IndexMap<String, String>>) -> Option<String> {
        if let Ok(value) = std::env::var(name) {
            return Some(value);
        }
        if let Some(value) = local.and_then(|map| map.get(name)) {
            return Some(value.clone());
        }
        self.dotenv.get(name).cloned()
    }

    fn append_variable(
        &self,
        out: &mut Expansion,
        name: &str,
        value: Option<String>,
        original: &str,
    ) {
        match value {
            Some(value) => {
                let inherited = std::env::var_os(name).is_none()
                    && match &self.local_sources {
                        Some((keys, sensitive)) if keys.contains(name) => sensitive.contains(name),
                        _ => self.sensitive_sources.contains(name),
                    };
                if !value.is_empty()
                    && (crate::secret_detection::credential_name(name)
                        || inherited
                        || crate::secret_detection::contains_credentials(&value))
                {
                    out.sensitive = true;
                }
                out.text.push_str(&value);
            }
            None => {
                out.text.push_str(original);
                out.unresolved.push(name.to_string());
            }
        }
    }

    pub fn document(&mut self, document: &mut Value) {
        let Value::Mapping(root) = document else {
            return;
        };
        for (key, value) in root.iter_mut() {
            let name = key_to_string(key).unwrap_or_default();
            if name.starts_with("x-") {
                continue;
            }
            if name == "services"
                && let Value::Mapping(services) = value
            {
                for (service_name, service) in services.iter_mut() {
                    let service_name = key_to_string(service_name).unwrap_or_default();
                    if inactive(service) {
                        continue;
                    }
                    self.service(&service_name, service);
                }
            } else {
                self.walk(value, &name);
            }
        }
    }

    fn service(&mut self, name: &str, service: &mut Value) {
        let path = format!("services.{name}");
        let Value::Mapping(fields) = service else {
            self.walk(service, &path);
            return;
        };
        for (key, value) in fields.iter_mut() {
            let field = key_to_string(key).unwrap_or_default();
            if field.starts_with("x-") {
                continue;
            }
            let field_path = format!("{path}.{field}");
            if field == "environment" {
                match value {
                    Value::Mapping(map) => {
                        for (key, item) in map.iter_mut() {
                            let key = key_to_string(key).unwrap_or_default();
                            let item_path = format!("{field_path}.{key}");
                            if item.is_null() {
                                if let Some((found, sensitive)) = self.inherited(&key) {
                                    if sensitive {
                                        self.secret_environment
                                            .insert((name.to_string(), key.clone()));
                                    }
                                    *item = Value::String(found);
                                }
                                continue;
                            }
                            self.current_environment = Some((name.to_string(), key.clone()));
                            self.secret_environment
                                .shift_remove(&(name.to_string(), key));
                            self.walk(item, &item_path);
                            self.current_environment = None;
                        }
                    }
                    Value::Sequence(items) => {
                        for (index, item) in items.iter_mut().enumerate() {
                            let item_path = format!("{field_path}.{index}");
                            let Value::String(text) = item else {
                                self.walk(item, &item_path);
                                continue;
                            };
                            if !text.contains('=') {
                                if !text.is_empty()
                                    && let Some((found, sensitive)) = self.inherited(text)
                                {
                                    if sensitive {
                                        self.secret_environment
                                            .insert((name.to_string(), text.clone()));
                                    }
                                    *text = format!("{text}={found}");
                                }
                                continue;
                            }
                            let expanded = self.expand(text, None, 0, &item_path);
                            self.report(&item_path, &expanded);
                            let key = expanded.text.split('=').next().unwrap_or("").to_string();
                            let pair = (name.to_string(), key);
                            if expanded.sensitive {
                                self.secret_environment.insert(pair);
                            } else {
                                self.secret_environment.shift_remove(&pair);
                            }
                            *text = expanded.text;
                        }
                    }
                    _ => self.walk(value, &field_path),
                }
                continue;
            }

            self.current_command = Some((name.to_string(), field.clone()));
            self.walk(value, &field_path);
            self.current_command = None;
        }
    }

    fn inherited(&self, name: &str) -> Option<(String, bool)> {
        self.lookup(name).map(|value| {
            let sensitive = !value.is_empty()
                && (crate::secret_detection::credential_name(name)
                    || (std::env::var_os(name).is_none() && self.sensitive_sources.contains(name))
                    || crate::secret_detection::contains_credentials(&value));
            (value, sensitive)
        })
    }

    fn walk(&mut self, value: &mut Value, path: &str) {
        match value {
            Value::String(text) => {
                if !text.contains('$') {
                    return;
                }
                let expanded = self.expand(text, None, 0, path);
                self.report(path, &expanded);
                if expanded.sensitive {
                    if let Some(environment) = &self.current_environment {
                        self.secret_environment.insert(environment.clone());
                    } else if let Some((service, field)) = &self.current_command
                        && matches!(
                            field.as_str(),
                            "command" | "entrypoint" | "healthcheck" | "image" | "labels"
                        )
                    {
                        self.errors.push(Diagnostic::error(
                            DiagnosticStage::Normalize,
                            format!(
                                "service {}: {field} interpolates a credential; move the credential to a secret environment variable or secret file",
                                serde_json::to_string(service).unwrap_or_default()
                            ),
                        ));
                    } else {
                        self.diagnostics.push(Diagnostic::manual_requirement(
                            DiagnosticStage::Normalize,
                            format!(
                                "{path}: interpolated credential is outside environment; verify that this field does not expose the credential"
                            ),
                        ));
                    }
                }
                let numeric_field =
                    self.current_command
                        .as_ref()
                        .is_some_and(|(service, field)| {
                            let base = format!("services.{service}.{field}");
                            (field == "healthcheck" && path == format!("{base}.retries"))
                                || (field == "ports"
                                    && path.starts_with(&format!("{base}."))
                                    && path.ends_with(".target"))
                        });
                *text = expanded.text;
                if numeric_field {
                    numeric(value);
                }
            }
            Value::Sequence(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    self.walk(item, &format!("{path}.{index}"));
                }
            }
            Value::Mapping(map) => {
                for (key, item) in map.iter_mut() {
                    let key = key_to_string(key).unwrap_or_default();
                    self.walk(item, &format!("{path}.{key}"));
                }
            }
            Value::Tagged(tagged) => self.walk(&mut tagged.value, path),
            _ => {}
        }
    }

    pub fn env_file_value(
        &mut self,
        value: &str,
        local: &IndexMap<String, String>,
        sensitive: &IndexSet<String>,
        path: &str,
        overridden: bool,
    ) -> (String, bool) {
        self.local_sources = Some((local.keys().cloned().collect(), sensitive.clone()));
        let expanded = self.expand(value, Some(local), 0, path);
        self.local_sources = None;
        if !overridden {
            self.report(path, &expanded);
        }
        (expanded.text, expanded.sensitive)
    }
}

fn merge(out: &mut Expansion, nested: Expansion) {
    out.text.push_str(&nested.text);
    out.unresolved.extend(nested.unresolved);
    out.sensitive |= nested.sensitive;
}

fn numeric(value: &mut Value) {
    if let Value::String(text) = value
        && !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && let Ok(number) = text.parse::<u64>()
    {
        *value = Value::Number(number.into());
    }
}

fn inactive(service: &Value) -> bool {
    service
        .get("profiles")
        .and_then(Value::as_sequence)
        .is_some_and(|profiles| !profiles.is_empty())
}

pub(super) fn needs_interpolation(document: &Value) -> bool {
    fn visit(value: &Value) -> bool {
        match value {
            Value::String(text) => text.contains('$'),
            Value::Sequence(items) => items.iter().any(visit),
            Value::Mapping(map) => map.values().any(visit),
            Value::Tagged(tagged) => visit(&tagged.value),
            _ => false,
        }
    }
    let Some(root) = document.as_mapping() else {
        return false;
    };
    if root
        .iter()
        .any(|(key, value)| !key.as_str().is_some_and(|k| k.starts_with("x-")) && visit(value))
    {
        return true;
    }
    document
        .get("services")
        .and_then(Value::as_mapping)
        .is_some_and(|services| {
            services.values().any(|service| {
                if inactive(service) {
                    return false;
                }
                if service.get("env_file").is_some() {
                    return true;
                }
                match service.get("environment") {
                    Some(Value::Mapping(map)) => map.values().any(Value::is_null),
                    Some(Value::Sequence(items)) => items
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|item| !item.contains('=')),
                    _ => false,
                }
            })
        })
}
