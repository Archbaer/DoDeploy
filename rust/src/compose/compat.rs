use super::*;

pub(super) fn parse_error(message: String) -> Diagnostic {
    Diagnostic::error(DiagnosticStage::Parse, message)
}

pub(super) struct Issue {
    pub(super) path: Vec<String>,
    pub(super) message: String,
}

impl Issue {
    pub(super) fn new(path: &[String], message: impl Into<String>) -> Self {
        Self {
            path: path.to_vec(),
            message: message.into(),
        }
    }
}

pub(super) fn format_issues(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(|issue| {
            let path = if issue.path.is_empty() {
                "(root)".to_string()
            } else {
                issue.path.join(".")
            };
            format!("{path}: {}", issue.message)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub(super) fn child(path: &[String], key: &str) -> Vec<String> {
    let mut next = path.to_vec();
    next.push(key.to_string());
    next
}

pub(super) fn non_finite_label(value: f64) -> Option<&'static str> {
    if value.is_nan() {
        Some("NaN")
    } else if value == f64::INFINITY {
        Some("Infinity")
    } else if value == f64::NEG_INFINITY {
        Some("-Infinity")
    } else {
        None
    }
}

pub(super) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) => {
            non_finite_label(number.as_f64().unwrap_or(f64::NAN)).unwrap_or("number")
        }
        Value::String(_) => "string",
        Value::Sequence(_) => "array",
        Value::Mapping(_) => "object",
        Value::Tagged(tagged) => type_name(&tagged.value),
    }
}

pub(super) fn expect_string(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => Err(format!(
            "Invalid input: expected string, received {}",
            type_name(value)
        )),
    }
}

pub(super) fn expect_number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(number) => match number.as_f64() {
            Some(number) if number.is_finite() => Ok(number),
            Some(number) => Err(format!(
                "Invalid input: expected number, received {}",
                non_finite_label(number).unwrap_or("number")
            )),
            None => Err(format!(
                "Invalid input: expected number, received {}",
                type_name(value)
            )),
        },
        _ => Err(format!(
            "Invalid input: expected number, received {}",
            type_name(value)
        )),
    }
}

pub(super) fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        _ => None,
    }
}

pub(super) fn key_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number_to_js_string(number)),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

pub(super) fn number_to_js_string(number: &Number) -> String {
    f64_to_js_string(number.as_f64().unwrap_or(f64::NAN))
}

pub(super) fn f64_to_js_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == f64::INFINITY {
        return "Infinity".to_string();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let absolute = value.abs();
    let exponential = format!("{absolute:e}");
    let (mantissa, exponent_text) = exponential
        .split_once('e')
        .expect("exponential float formatting contains an exponent");
    let digits: String = mantissa
        .chars()
        .filter(|character| *character != '.')
        .collect();
    let exponent: i32 = exponent_text.parse().expect("valid float exponent");
    let digit_count = digits.len() as i32;
    let point_position = exponent + 1;
    let body = if digit_count <= point_position && point_position <= 21 {
        let mut text = digits;
        text.extend(std::iter::repeat_n(
            '0',
            (point_position - digit_count) as usize,
        ));
        text
    } else if 0 < point_position && point_position <= 21 {
        let split = point_position as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    } else if -6 < point_position && point_position <= 0 {
        let zeros = (-point_position) as usize;
        format!("0.{}{}", "0".repeat(zeros), digits)
    } else {
        let exponent_sign = if exponent >= 0 { "+" } else { "-" };
        let exponent_absolute = exponent.abs();
        if digits.len() == 1 {
            format!("{}e{}{}", digits, exponent_sign, exponent_absolute)
        } else {
            format!(
                "{}.{}e{}{}",
                &digits[..1],
                &digits[1..],
                exponent_sign,
                exponent_absolute
            )
        }
    };
    format!("{sign}{body}")
}

pub(super) fn value_to_js_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => {
            let numeric = number.as_f64()?;
            if numeric.is_finite() {
                Some(f64_to_js_string(numeric))
            } else {
                None
            }
        }
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

pub(super) fn js_object_key_is_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 {
        return None;
    }
    if key.len() > 1 && key.starts_with('0') {
        return None;
    }
    if !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u64 = key.parse().ok()?;
    if value <= 4_294_967_294 {
        Some(value as u32)
    } else {
        None
    }
}

pub(super) fn reorder_js_keys(map: IndexMap<String, String>) -> IndexMap<String, String> {
    let mut indexed = Vec::new();
    let mut others = Vec::new();
    for (key, value) in map {
        if let Some(index) = js_object_key_is_index(&key) {
            indexed.push((index, key, value));
        } else {
            others.push((key, value));
        }
    }
    indexed.sort_by_key(|(index, _, _)| *index);
    let mut ordered = IndexMap::with_capacity(indexed.len() + others.len());
    for (_, key, value) in indexed {
        ordered.insert(key, value);
    }
    for (key, value) in others {
        ordered.insert(key, value);
    }
    ordered
}
