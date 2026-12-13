use indexmap::IndexMap;

/// Sanitize an arbitrary service/volume name into a valid Terraform resource label.
pub fn tf_name(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        return "app".to_string();
    }
    if out.as_bytes()[0].is_ascii_digit() {
        out.insert_str(0, "x-");
    }
    out
}

/// Return an error message when distinct names sanitize to the same Terraform label.
pub fn duplicate_label_error(names: &[String], what: &str) -> Option<String> {
    let mut seen: Vec<(String, &str)> = Vec::new();
    for name in names {
        let label = tf_name(name);
        if let Some((_, existing)) = seen.iter().find(|(item, _)| *item == label) {
            return Some(format!(
                "{what} names \"{existing}\" and \"{name}\" both sanitize to Terraform label \"{label}\" — rename one of them"
            ));
        }
        seen.push((label, name.as_str()));
    }
    None
}

/// Quote a string as an HCL string literal.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    let chars: Vec<char> = value.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' if chars.get(i + 1) == Some(&'{') => {
                out.push_str("$${");
                i += 1;
            }
            '%' if chars.get(i + 1) == Some(&'{') => {
                out.push_str("%%{");
                i += 1;
            }
            other => out.push(other),
        }
        i += 1;
    }
    out.push('"');
    out
}

/// Render a flat HCL block. Attribute values must be valid HCL expressions.
pub fn block(block_type: &str, labels: &[&str], attrs: &[(&str, String)]) -> String {
    let mut out = block_type.to_string();
    for label in labels {
        out.push(' ');
        out.push_str(&quote(label));
    }
    out.push_str(" {\n");
    for (key, value) in attrs {
        out.push_str("  ");
        out.push_str(key);
        out.push_str(" = ");
        out.push_str(value);
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

struct AlignGroupEntry {
    index: usize,
    indent: String,
    key: String,
    value: String,
}

/// Align adjacent single-line attributes emitted by templates.
pub fn align_attributes(source: &str) -> String {
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut group: Vec<AlignGroupEntry> = Vec::new();
    let mut heredoc: Option<String> = None;

    let flush = |lines: &mut Vec<String>, group: &mut Vec<AlignGroupEntry>| {
        let width = group.iter().map(|entry| entry.key.len()).max().unwrap_or(0);
        for entry in group.iter() {
            lines[entry.index] = format!(
                "{}{:<width$} = {}",
                entry.indent,
                entry.key,
                entry.value,
                width = width
            );
        }
        group.clear();
    };

    for index in 0..lines.len() {
        let line = lines[index].clone();
        if let Some(delim) = heredoc.clone() {
            if line.trim() == delim {
                heredoc = None;
            }
            continue;
        }
        let Some((indent, key, value)) = parse_attribute_line(&line) else {
            flush(&mut lines, &mut group);
            continue;
        };
        if value.ends_with('[') || value.ends_with('{') {
            flush(&mut lines, &mut group);
            lines[index] = format!("{indent}{key} = {value}");
            continue;
        }
        if group.first().is_some_and(|entry| entry.indent != indent) {
            flush(&mut lines, &mut group);
        }
        let delimiter = parse_heredoc(&value);
        group.push(AlignGroupEntry {
            index,
            indent,
            key,
            value,
        });
        heredoc = delimiter;
    }
    flush(&mut lines, &mut group);
    lines.join("\n")
}

fn parse_attribute_line(line: &str) -> Option<(String, String, String)> {
    let bytes = line.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() && bytes[pos] == b' ' {
        pos += 1;
    }
    let indent_end = pos;
    let key_start = pos;
    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
            pos += 1;
        } else {
            break;
        }
    }
    if pos == key_start {
        return None;
    }
    let key = &line[key_start..pos];
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= bytes.len() || bytes[pos] != b'=' {
        return None;
    }
    pos += 1;
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    Some((
        line[..indent_end].to_string(),
        key.to_string(),
        line[pos..].to_string(),
    ))
}

fn parse_heredoc(value: &str) -> Option<String> {
    let rest = value.strip_prefix("<<")?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    Some(rest.to_string())
}

pub fn align_files(files: IndexMap<String, String>) -> IndexMap<String, String> {
    files
        .into_iter()
        .map(|(name, source)| (name, align_attributes(&source)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_names() {
        assert_eq!(tf_name("API Service"), "api-service");
        assert_eq!(tf_name("my_app"), "my-app");
        assert_eq!(tf_name("Web.Frontend/2"), "web-frontend-2");
        assert_eq!(tf_name("UPPER"), "upper");
    }

    #[test]
    fn sanitizes_names_to_valid_terraform_identifiers() {
        assert_eq!(tf_name("!!!"), "app");
        assert_eq!(tf_name("---"), "app");
        assert_eq!(tf_name("服务"), "app");
        assert_eq!(tf_name("123"), "x-123");
        assert_eq!(tf_name("9api"), "x-9api");
        assert_eq!(tf_name("---api---"), "api");
        assert_eq!(tf_name("café"), "caf");
        for raw in [
            "!!!",
            "123",
            "9api",
            "服务",
            "---api---",
            "café",
            "API Service",
        ] {
            let label = tf_name(raw);
            assert!(!label.is_empty(), "{raw:?} produced an empty label");
            assert!(
                label
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_'),
                "{raw:?} produced label {label:?} starting with an invalid character"
            );
            assert!(
                label
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'),
                "{raw:?} produced label {label:?} with invalid characters"
            );
        }
        assert!(
            duplicate_label_error(&["!!!".to_string(), "app".to_string()], "service").is_some()
        );
    }

    #[test]
    fn quotes_hcl_strings() {
        assert_eq!(quote("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote("${var.db_password}"), "\"$${var.db_password}\"");
        assert_eq!(
            quote("%{ if true }changed%{ endif }"),
            "\"%%{ if true }changed%%{ endif }\""
        );
        assert_eq!(
            quote("first\nsecond\r\nthird\tend"),
            "\"first\\nsecond\\r\\nthird\\tend\""
        );
        assert_eq!(quote("a\\b${c}"), "\"a\\\\b$${c}\"");
    }

    #[test]
    fn renders_blocks() {
        assert_eq!(
            block(
                "resource",
                &["aws_vpc", "main"],
                &[("cidr_block", "\"10.0.0.0/16\"".to_string())]
            ),
            "resource \"aws_vpc\" \"main\" {\n  cidr_block = \"10.0.0.0/16\"\n}\n"
        );
    }

    #[test]
    fn aligns_attributes_and_heredocs() {
        let source = "  name = \"api\"\n  image = \"api:1\"\n  command = [\"node\", \"worker.js\"]\n  container_definitions    = jsonencode([\n    {\n      image = \"api:1\"\n      portMappings = [{ containerPort = 80 }]\n    }\n  ])";
        let expected = "  name    = \"api\"\n  image   = \"api:1\"\n  command = [\"node\", \"worker.js\"]\n  container_definitions = jsonencode([\n    {\n      image        = \"api:1\"\n      portMappings = [{ containerPort = 80 }]\n    }\n  ])";
        assert_eq!(align_attributes(source), expected);

        let heredoc = "  instance_type = \"t3.small\"\n  user_data = <<-EOF\nname=literal\n  shell_value = preserve spacing\n# shell comment = untouched\nEOF\n  tags = { Project = \"test\" }\n\n  image = \"value = stays\"\n  longer = \"# stays\" # TODO: keep this comment\n";
        let aligned = "  instance_type = \"t3.small\"\n  user_data     = <<-EOF\nname=literal\n  shell_value = preserve spacing\n# shell comment = untouched\nEOF\n  tags          = { Project = \"test\" }\n\n  image  = \"value = stays\"\n  longer = \"# stays\" # TODO: keep this comment\n";
        assert_eq!(align_attributes(heredoc), aligned);
        assert_eq!(align_attributes(aligned), aligned);
    }

    #[test]
    fn detects_duplicate_labels() {
        let error =
            duplicate_label_error(&["api-one".to_string(), "api_one".to_string()], "service")
                .unwrap();
        assert!(error.contains("sanitize to Terraform label \"api-one\""));
    }
}
