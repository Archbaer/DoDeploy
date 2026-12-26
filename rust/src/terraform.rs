use std::collections::BTreeSet;

use indexmap::IndexMap;

use crate::ir::ProviderId;

#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub kind: String,
    pub labels: Vec<String>,
    pub start: usize,
    pub end: usize,
}

/// Split generated Terraform into top-level blocks. Nested braces, strings,
/// comments, and heredocs are respected.
pub(crate) fn blocks(content: &str) -> Vec<Block> {
    let bytes = content.as_bytes();
    let mut result = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    let mut current: Option<Block> = None;

    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'"' => {
                i = skip_string(bytes, i);
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') => {
                if let Some(end) = skip_heredoc(content, i) {
                    i = end;
                    continue;
                }
            }
            b'{' => {
                if depth == 0 {
                    let start = content[..i].rfind('\n').map_or(0, |pos| pos + 1);
                    let header = content[start..i].trim();
                    let kind = header.split_whitespace().next().unwrap_or("").to_string();
                    let labels = header
                        .split('"')
                        .skip(1)
                        .step_by(2)
                        .map(str::to_string)
                        .collect();
                    current = Some(Block {
                        kind,
                        labels,
                        start,
                        end: content.len(),
                    });
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some(mut block) = current.take()
                {
                    block.end = i + 1;
                    result.push(block);
                }
            }
            _ => {}
        }
        i += 1;
    }
    result
}

fn skip_string(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            b'$' | b'%' if bytes.get(i + 1) == Some(&b'{') => {
                // Template expressions can contain nested quoted strings.
                if i > start + 1 && bytes[i - 1] == bytes[i] {
                    i += 2;
                    continue;
                }
                i += 2;
                let mut depth = 1;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'"' => {
                            i = skip_string(bytes, i);
                            continue;
                        }
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'\n' => return i,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_heredoc(content: &str, start: usize) -> Option<usize> {
    let rest = &content[start + 2..];
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let marker: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if marker.is_empty() {
        return None;
    }
    let mut pos = start + content[start..].find('\n')? + 1;
    while pos < content.len() {
        let end = content[pos..].find('\n').map_or(content.len(), |n| pos + n);
        if content[pos..end].trim() == marker {
            return Some(end);
        }
        pos = end + 1;
    }
    Some(content.len())
}

#[derive(Debug, Clone)]
pub(crate) struct Resource {
    pub kind: String,
    pub label: String,
    pub body: String,
}

impl Resource {
    pub fn address(&self) -> String {
        format!("{}.{}", self.kind, self.label)
    }
}

pub(crate) fn resources(files: &IndexMap<String, String>) -> Vec<Resource> {
    let mut result = Vec::new();
    for content in files.values() {
        for block in blocks(content) {
            if block.kind == "resource" && block.labels.len() == 2 {
                result.push(Resource {
                    kind: block.labels[0].clone(),
                    label: block.labels[1].clone(),
                    body: content[block.start..block.end].to_string(),
                });
            }
        }
    }
    result
}

/// Return the value of a direct attribute of a block, excluding nested blocks.
pub(crate) fn attribute(body: &str, name: &str) -> Option<String> {
    find_attribute(body, name).map(|(start, end)| {
        let line = &body[start..end];
        line.split_once('=')
            .map(|(_, value)| strip_comment(value).trim().to_string())
            .unwrap_or_default()
    })
}

fn strip_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = skip_string(bytes, i);
                continue;
            }
            b'#' => return &value[..i],
            b'/' if matches!(bytes.get(i + 1), Some(b'/') | Some(b'*')) => return &value[..i],
            _ => i += 1,
        }
    }
    value
}

/// Byte range of a direct, single-line attribute, excluding its newline.
pub(crate) fn find_attribute(body: &str, name: &str) -> Option<(usize, usize)> {
    let bytes = body.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        let line_end = body[i..].find('\n').map_or(body.len(), |n| i + n);
        if depth == 1 {
            let line = &body[i..line_end];
            if let Some((key, _)) = line.split_once('=')
                && key.trim() == name
            {
                return Some((i, line_end));
            }
        }
        while i < line_end {
            match bytes[i] {
                b'#' => break,
                b'/' if bytes.get(i + 1) == Some(&b'/') => break,
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                b'"' => {
                    i = skip_string(bytes, i);
                    continue;
                }
                b'<' if bytes.get(i + 1) == Some(&b'<') => {
                    if let Some(end) = skip_heredoc(body, i) {
                        i = end;
                        continue;
                    }
                }
                b'{' | b'[' | b'(' => depth += 1,
                b'}' | b']' | b')' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        if i <= line_end {
            i = line_end + 1;
        } else {
            // A heredoc ended on a later line; continue after that line.
            i = body[i..].find('\n').map_or(body.len(), |n| i + n + 1);
        }
    }
    None
}

pub(crate) fn decode_string(value: &str) -> Option<String> {
    let decoded: String = serde_json::from_str(value.trim()).ok()?;
    Some(decoded.replace("$${", "${").replace("%%{", "%{"))
}

pub(crate) fn variable_default(files: &IndexMap<String, String>, name: &str) -> Option<String> {
    for content in files.values() {
        for block in blocks(content) {
            if block.kind == "variable" && block.labels.first().is_some_and(|l| l == name) {
                return attribute(&content[block.start..block.end], "default")
                    .and_then(|value| decode_string(&value));
            }
        }
    }
    None
}

pub(crate) fn providers(files: &IndexMap<String, String>) -> BTreeSet<&'static str> {
    let mut declared = BTreeSet::new();
    let mut inferred = BTreeSet::new();
    for content in files.values() {
        for block in blocks(content) {
            let Some(label) = block.labels.first() else {
                continue;
            };
            if block.kind == "provider" {
                match label.as_str() {
                    "aws" => {
                        declared.insert(ProviderId::Aws.as_str());
                    }
                    "google" | "google-beta" => {
                        declared.insert(ProviderId::Gcp.as_str());
                    }
                    "azurerm" => {
                        declared.insert(ProviderId::Azure.as_str());
                    }
                    _ => {}
                }
            } else if block.kind == "resource" {
                if label.starts_with("aws_") {
                    inferred.insert("aws");
                } else if label.starts_with("google_") {
                    inferred.insert("gcp");
                } else if label.starts_with("azurerm_") {
                    inferred.insert("azure");
                }
            }
        }
    }
    if declared.is_empty() {
        inferred
    } else {
        declared
    }
}

/// Extract backend declarations, including their normalized configuration.
pub(crate) fn backends(files: &IndexMap<String, String>) -> Vec<String> {
    let mut result = BTreeSet::new();
    for content in files.values() {
        for block in blocks(content) {
            if block.kind != "terraform" {
                continue;
            }
            let body = &content[block.start..block.end];
            let Some(open) = body.find('{') else {
                continue;
            };
            let inner = &body[open + 1..body.len().saturating_sub(1)];
            for nested in blocks(inner) {
                if nested.kind == "backend" || nested.kind == "cloud" {
                    let text = &inner[nested.start..nested.end];
                    let normalized = text
                        .lines()
                        .map(|line| strip_comment(line).trim())
                        .filter(|line| !line.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    result.insert(normalized);
                }
            }
        }
    }
    result.into_iter().collect()
}
