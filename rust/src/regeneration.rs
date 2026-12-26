use std::collections::{BTreeMap, BTreeSet};

use indexmap::IndexMap;
use serde_json::Value;

use crate::ir::{Budget, Diagnostic, DiagnosticStage, ProjectIR};
use crate::terraform::{self, Resource};
use crate::write::PreviousDeployment;

fn stateful(kind: &str) -> bool {
    matches!(
        kind,
        "aws_db_instance"
            | "aws_docdb_cluster"
            | "aws_docdb_cluster_instance"
            | "aws_elasticache_cluster"
            | "aws_elasticache_replication_group"
            | "aws_elasticache_serverless_cache"
            | "aws_s3_bucket"
            | "aws_s3_object"
            | "aws_efs_file_system"
            | "aws_ebs_volume"
            | "aws_dynamodb_table"
            | "aws_secretsmanager_secret"
            | "aws_secretsmanager_secret_version"
            | "aws_ecr_repository"
            | "aws_kms_key"
            | "google_sql_database_instance"
            | "google_sql_database"
            | "google_sql_user"
            | "google_redis_instance"
            | "google_storage_bucket"
            | "google_storage_bucket_object"
            | "google_filestore_instance"
            | "google_compute_disk"
            | "google_secret_manager_secret"
            | "google_secret_manager_secret_version"
            | "google_artifact_registry_repository"
            | "google_kms_crypto_key"
            | "azurerm_postgresql_flexible_server"
            | "azurerm_postgresql_flexible_server_database"
            | "azurerm_postgresql_server"
            | "azurerm_postgresql_database"
            | "azurerm_mysql_flexible_server"
            | "azurerm_mysql_flexible_database"
            | "azurerm_mysql_server"
            | "azurerm_mysql_database"
            | "azurerm_redis_cache"
            | "azurerm_storage_account"
            | "azurerm_storage_container"
            | "azurerm_storage_share"
            | "azurerm_cosmosdb_account"
            | "azurerm_key_vault"
            | "azurerm_key_vault_secret"
            | "azurerm_container_registry"
            | "azurerm_resource_group"
            | "azurerm_managed_disk"
            | "random_password"
            | "random_id"
    )
}

fn addresses(files: &IndexMap<String, String>) -> BTreeMap<String, Resource> {
    terraform::resources(files)
        .into_iter()
        .map(|resource| (resource.address(), resource))
        .collect()
}

fn address_prefix(value: &str) -> String {
    let value = value.trim();
    let end = value.find('[').unwrap_or(value.len());
    value[..end].trim().to_string()
}

fn moved_addresses(
    files: &IndexMap<String, String>,
    available: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    for content in files.values() {
        for block in terraform::blocks(content) {
            if block.kind == "moved" {
                let body = &content[block.start..block.end];
                if let (Some(from), Some(to)) = (
                    terraform::attribute(body, "from"),
                    terraform::attribute(body, "to"),
                ) && available.contains(&address_prefix(&to))
                {
                    result.insert(address_prefix(&from));
                }
            }
        }
    }
    result
}

fn budget_name(budget: Budget) -> &'static str {
    match budget {
        Budget::Cheapest => "cheapest",
        Budget::Balanced => "balanced",
        Budget::Production => "production",
    }
}

fn describe_backend(backends: &[String]) -> String {
    if backends.is_empty() {
        "local (default)".to_string()
    } else {
        backends.join("; ")
    }
}

fn manual(message: impl Into<String>) -> Diagnostic {
    Diagnostic::manual_requirement(DiagnosticStage::Write, message)
}

pub(crate) fn diagnostics(
    dir: &str,
    previous: &PreviousDeployment,
    ir: &ProjectIR,
    files: &IndexMap<String, String>,
) -> Result<Vec<Diagnostic>, String> {
    let mut result = Vec::new();
    if !previous.exists {
        return Ok(result);
    }
    let old = addresses(&previous.files);
    let new = addresses(files);
    let available: BTreeSet<String> = new.keys().cloned().collect();
    let moved = moved_addresses(files, &available);
    let removed: BTreeSet<String> = old
        .keys()
        .filter(|address| !new.contains_key(*address) && !moved.contains(*address))
        .cloned()
        .collect();

    let removed_state: Vec<&str> = removed
        .iter()
        .filter(|address| stateful(&old[*address].kind))
        .map(String::as_str)
        .collect();
    if !removed_state.is_empty() {
        result.push(manual(format!(
            "regeneration removes stateful resources: {}; back up their data and review a saved Terraform plan before applying, or retain them with a Terraform removed block and lifecycle {{ destroy = false }}",
            removed_state.join(", ")
        )));
    }

    let old_backend = terraform::backends(&previous.files);
    let new_backend = terraform::backends(files);
    if old_backend != new_backend {
        result.push(manual(format!(
            "Terraform backend changes from {} to {}; migrate the existing state deliberately with terraform init -migrate-state and verify terraform state list before planning",
            describe_backend(&old_backend),
            describe_backend(&new_backend)
        )));
    }

    let old_region = previous
        .metadata
        .region
        .clone()
        .or_else(|| terraform::variable_default(&previous.files, "region"));
    if let Some(old_region) = old_region
        && old_region != ir.meta.region
    {
        result.push(manual(format!(
            "deployment region changes from {:?} to {:?}; changing regions can replace existing resources, so review a saved Terraform plan and migrate data as needed",
            old_region, ir.meta.region
        )));
    }

    let old_budget = previous.metadata.budget;
    let budget_change = match old_budget {
        Some(old_budget) if old_budget != ir.meta.budget => Some(format!(
            "deployment budget changes from {} to {}",
            budget_name(old_budget),
            budget_name(ir.meta.budget)
        )),
        None if !old_backend.is_empty() && ir.meta.budget != Budget::Production => Some(format!(
            "deployment budget changes from the previous production configuration to {}",
            budget_name(ir.meta.budget)
        )),
        None if old_backend.is_empty() && ir.meta.budget == Budget::Production => {
            Some("deployment budget changes to production".to_string())
        }
        _ => None,
    };
    if let Some(change) = budget_change {
        result.push(manual(format!(
            "{change}; review a saved Terraform plan for changes to availability, protection, and state storage"
        )));
    }

    let custom = crate::write::custom_terraform(dir, files, &mut result)?;
    let mut declared = available;
    for (name, content) in &custom {
        declared.extend(custom_declarations(name, content));
    }

    // Removed input variables can also break custom configuration.
    let mut candidates = removed;
    let next = declarations(files, "variable");
    for name in declarations(&previous.files, "variable") {
        if !next.contains(&name) {
            candidates.insert(format!("var.{name}"));
        }
    }

    for (name, content) in &custom {
        let references = if name.ends_with(".tf.json") {
            json_references(content)
        } else {
            // Migration blocks intentionally name resources that were removed.
            let mut active = content.clone();
            for block in terraform::blocks(content).into_iter().rev() {
                if matches!(block.kind.as_str(), "removed" | "moved") {
                    active.replace_range(block.start..block.end, "");
                }
            }
            hcl_references(&active)
        };
        let broken: Vec<&str> = candidates
            .iter()
            .filter(|address| !declared.contains(*address) && references.contains(*address))
            .map(String::as_str)
            .collect();
        if !broken.is_empty() {
            result.push(manual(format!(
                "custom Terraform file {name} references removed addresses: {}; the custom file was preserved, update or remove these references before running Terraform",
                broken.join(", ")
            )));
        }
    }
    Ok(result)
}

fn declarations(files: &IndexMap<String, String>, kind: &str) -> BTreeSet<String> {
    files
        .values()
        .flat_map(|content| {
            terraform::blocks(content)
                .into_iter()
                .filter(|block| block.kind == kind)
                .filter_map(|block| block.labels.first().cloned())
                .collect::<Vec<_>>()
        })
        .collect()
}

fn identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Collect dotted Terraform references, ignoring comments and literal strings
/// while retaining expressions interpolated into strings.
fn hcl_references(content: &str) -> BTreeSet<String> {
    let chars: Vec<char> = content.chars().collect();
    let mut code = String::with_capacity(content.len());
    scan(&chars, &mut 0, &mut code, false);
    collect_references(&code)
}

fn scan(chars: &[char], i: &mut usize, code: &mut String, interpolation: bool) {
    let mut braces = 0;
    while *i < chars.len() {
        let c = chars[*i];
        let next = chars.get(*i + 1).copied();
        if c == '#' || (c == '/' && next == Some('/')) {
            while *i < chars.len() && chars[*i] != '\n' {
                *i += 1;
            }
            code.push('\n');
        } else if c == '/' && next == Some('*') {
            *i += 2;
            while *i + 1 < chars.len() && !(chars[*i] == '*' && chars[*i + 1] == '/') {
                *i += 1;
            }
            *i = (*i + 2).min(chars.len());
            code.push(' ');
        } else if c == '"' {
            *i += 1;
            code.push(' ');
            while *i < chars.len() {
                let c = chars[*i];
                if c == '\\' {
                    *i = (*i + 2).min(chars.len());
                } else if c == '"' {
                    *i += 1;
                    break;
                } else if (c == '$' || c == '%')
                    && chars.get(*i + 1) == Some(&c)
                    && chars.get(*i + 2) == Some(&'{')
                {
                    *i += 3;
                } else if (c == '$' || c == '%') && chars.get(*i + 1) == Some(&'{') {
                    *i += 2;
                    code.push(' ');
                    scan(chars, i, code, true);
                    code.push(' ');
                } else {
                    *i += 1;
                }
            }
        } else if c == '<' && next == Some('<') && heredoc(chars, *i).is_some() {
            let (marker, body_start) = heredoc(chars, *i).unwrap();
            *i = body_start;
            while *i < chars.len() {
                let end = chars[*i..]
                    .iter()
                    .position(|c| *c == '\n')
                    .map_or(chars.len(), |n| *i + n);
                let line: String = chars[*i..end].iter().collect();
                if line.trim() == marker {
                    *i = end;
                    break;
                }
                // Scan interpolated expressions within the heredoc line.
                let mut j = *i;
                while j < end {
                    if (chars[j] == '$' || chars[j] == '%') && chars.get(j + 1) == Some(&'{') {
                        j += 2;
                        scan(chars, &mut j, code, true);
                        code.push(' ');
                    } else {
                        j += 1;
                    }
                }
                *i = (end.max(j) + 1).min(chars.len());
            }
        } else {
            *i += 1;
            if interpolation {
                if c == '{' {
                    braces += 1;
                } else if c == '}' {
                    if braces == 0 {
                        return;
                    }
                    braces -= 1;
                }
            }
            code.push(c);
        }
    }
}

fn heredoc(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut i = start + 2;
    if chars.get(i) == Some(&'-') {
        i += 1;
    }
    let begin = i;
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    if i == begin {
        return None;
    }
    let marker = chars[begin..i].iter().collect();
    while i < chars.len() && chars[i] != '\n' {
        i += 1;
    }
    Some((marker, (i + 1).min(chars.len())))
}

fn collect_references(code: &str) -> BTreeSet<String> {
    let chars: Vec<char> = code.chars().collect();
    let mut result = BTreeSet::new();
    let mut i = 0;
    while i < chars.len() {
        if !identifier(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && identifier(chars[i]) {
            i += 1;
        }
        let first: String = chars[start..i].iter().collect();
        let mut j = i;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if chars.get(j) == Some(&'.') {
            j += 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let second_start = j;
            while j < chars.len() && identifier(chars[j]) {
                j += 1;
            }
            if j > second_start {
                let second: String = chars[second_start..j].iter().collect();
                let preceded_by_dot = start > 0 && chars[start - 1] == '.';
                if !preceded_by_dot {
                    result.insert(format!("{first}.{second}"));
                }
            }
        }
    }
    result
}

fn json_references(content: &str) -> BTreeSet<String> {
    fn visit(value: &Value, result: &mut BTreeSet<String>) {
        match value {
            Value::String(text) => {
                // In Terraform JSON, strings are templates. A bare reference is
                // also accepted by some Terraform versions.
                let chars: Vec<char> = text.chars().collect();
                let mut code = String::new();
                let mut i = 0;
                let mut found = false;
                while i < chars.len() {
                    if (chars[i] == '$' || chars[i] == '%') && chars.get(i + 1) == Some(&'{') {
                        if i > 0 && chars[i - 1] == chars[i] {
                            i += 2;
                            continue;
                        }
                        found = true;
                        i += 2;
                        scan(&chars, &mut i, &mut code, true);
                        code.push(' ');
                    } else {
                        i += 1;
                    }
                }
                if !found {
                    let trimmed = text.trim();
                    if trimmed.contains('.')
                        && trimmed
                            .chars()
                            .all(|c| identifier(c) || matches!(c, '.' | '[' | ']' | '"' | '*'))
                    {
                        code.push_str(trimmed);
                    }
                }
                result.extend(collect_references(&code));
            }
            Value::Array(values) => values.iter().for_each(|value| visit(value, result)),
            Value::Object(values) => values.values().for_each(|value| visit(value, result)),
            _ => {}
        }
    }
    let mut result = BTreeSet::new();
    if let Ok(mut value) = serde_json::from_str::<Value>(content) {
        if let Some(object) = value.as_object_mut() {
            object.remove("removed");
            object.remove("moved");
        }
        visit(&value, &mut result);
    }
    result
}

fn custom_declarations(name: &str, content: &str) -> BTreeSet<String> {
    let mut result = BTreeSet::new();
    if name.ends_with(".tf.json") {
        if let Ok(value) = serde_json::from_str::<Value>(content) {
            if let Some(resources) = value.get("resource").and_then(Value::as_object) {
                for (kind, entries) in resources {
                    if let Some(entries) = entries.as_object() {
                        for label in entries.keys() {
                            result.insert(format!("{kind}.{label}"));
                        }
                    }
                }
            }
            if let Some(variables) = value.get("variable").and_then(Value::as_object) {
                for name in variables.keys() {
                    result.insert(format!("var.{name}"));
                }
            }
        }
    } else {
        for block in terraform::blocks(content) {
            match (block.kind.as_str(), block.labels.as_slice()) {
                ("resource", [kind, label]) => {
                    result.insert(format!("{kind}.{label}"));
                }
                ("variable", [name]) => {
                    result.insert(format!("var.{name}"));
                }
                _ => {}
            }
        }
    }
    result
}

/// Build a bounded, line-oriented diff from the destination to the new output.
pub(crate) fn preview_diffs(
    dir: &str,
    previous: &PreviousDeployment,
    files: &IndexMap<String, String>,
) -> Result<Vec<Diagnostic>, String> {
    let path = crate::write::output_path(dir);
    let mut names: BTreeSet<&String> = files.keys().collect();
    names.extend(previous.files.keys());
    let mut result = Vec::new();
    for name in names {
        let current = crate::write::read_regular(&path.join(name))?;
        let before = match current {
            Some(content) => match String::from_utf8(content) {
                Ok(content) => content,
                Err(_) => {
                    result.push(Diagnostic::warning(
                        DiagnosticStage::Write,
                        format!("cannot show a diff for {name}: destination file is not UTF-8"),
                    ));
                    continue;
                }
            },
            None => String::new(),
        };
        let after = files.get(name).map(String::as_str).unwrap_or("");
        let before = before.replace("\r\n", "\n");
        if before == after {
            continue;
        }
        if !previous.exists && before.is_empty() {
            continue;
        }
        let diff = line_diff(&before, after);
        result.push(Diagnostic {
            stage: DiagnosticStage::Write,
            severity: crate::ir::DiagnosticSeverity::Info,
            message: format!("preview diff for {name} (destination -> generated):\n{diff}"),
            rule_id: None,
        });
    }
    Ok(result)
}

fn redact(line: &str) -> String {
    if crate::secret_detection::contains_credentials(line) {
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        return format!("{indent}[redacted]");
    }
    let lower = line.to_ascii_lowercase();
    let sensitive = [
        "password",
        "secret",
        "token",
        "auth_token",
        "api_key",
        "private_key",
    ]
    .iter()
    .any(|word| lower.contains(word));
    if sensitive && line.contains('"') {
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        if let Some((key, _)) = line.split_once('=') {
            return format!("{indent}{} = [redacted]", key.trim());
        }
        return format!("{indent}[redacted]");
    }
    if let Some(scheme) = line.find("://") {
        let rest = &line[scheme + 3..];
        if rest.contains('@') {
            return "[redacted connection]".to_string();
        }
    }
    line.to_string()
}

fn line_diff(before: &str, after: &str) -> String {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix
        && suffix < b.len() - prefix
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old = &a[prefix..a.len() - suffix];
    let new = &b[prefix..b.len() - suffix];

    // (operation, line index in the relevant file)
    let mut edits: Vec<(char, usize, &str)> = Vec::new();
    if old.len().saturating_mul(new.len()) <= 1_000_000 {
        let width = new.len() + 1;
        let mut table = vec![0u32; (old.len() + 1) * width];
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                table[i * width + j] = if old[i] == new[j] {
                    table[(i + 1) * width + j + 1] + 1
                } else {
                    table[(i + 1) * width + j].max(table[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < old.len() || j < new.len() {
            if i < old.len() && j < new.len() && old[i] == new[j] {
                edits.push((' ', prefix + i + 1, old[i]));
                i += 1;
                j += 1;
            } else if i < old.len()
                && (j == new.len() || table[(i + 1) * width + j] >= table[i * width + j + 1])
            {
                edits.push(('-', prefix + i + 1, old[i]));
                i += 1;
            } else {
                edits.push(('+', prefix + j + 1, new[j]));
                j += 1;
            }
        }
    } else {
        edits.extend(
            old.iter()
                .enumerate()
                .map(|(i, line)| ('-', prefix + i + 1, *line)),
        );
        edits.extend(
            new.iter()
                .enumerate()
                .map(|(i, line)| ('+', prefix + i + 1, *line)),
        );
    }

    let mut output = Vec::new();
    let mut omitted = false;
    let mut truncated = false;
    for (index, (operation, line_number, line)) in edits.iter().enumerate() {
        let start = index.saturating_sub(2);
        let end = (index + 3).min(edits.len());
        let visible = edits[start..end].iter().any(|(op, _, _)| *op != ' ');
        if !visible {
            omitted = true;
            continue;
        }
        if output.len() >= 120 {
            truncated = true;
            break;
        }
        if omitted && !output.is_empty() {
            output.push("...".to_string());
        }
        omitted = false;
        if *operation == ' ' {
            output.push(format!("  {}", redact(line)));
        } else {
            output.push(format!("{operation} {line_number}: {}", redact(line)));
        }
    }
    if truncated {
        output
            .push("... diff truncated; compare the destination file with the preview".to_string());
    }
    output.join("\n")
}
