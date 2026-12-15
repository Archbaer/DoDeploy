use serde::Serialize;
use serde_json::{Map, Value};

use crate::ir::Meta;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestionKind {
    Text,
    Select,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextFormat {
    #[default]
    Free,
    Port,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestionOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl QuestionOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            hint: None,
            description: None,
        }
    }

    pub fn hint(
        value: impl Into<String>,
        label: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            hint: Some(hint.into()),
            description: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum DefaultValue {
    Text(String),
    Bool(bool),
}

fn map_is_empty(map: &Map<String, Value>) -> bool {
    map.is_empty()
}

/// Single metadata model shared by every interview driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub id: String,
    pub kind: QuestionKind,
    pub prompt: String,
    pub why: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<QuestionOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<DefaultValue>,
    #[serde(skip_serializing_if = "map_is_empty")]
    pub state: Map<String, Value>,
    #[serde(skip)]
    pub format: TextFormat,
}

impl Question {
    pub fn text(id: impl Into<String>, prompt: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: QuestionKind::Text,
            prompt: prompt.into(),
            why: why.into(),
            details: Vec::new(),
            options: Vec::new(),
            default: None,
            state: Map::new(),
            format: TextFormat::Free,
        }
    }

    pub fn select(
        id: impl Into<String>,
        prompt: impl Into<String>,
        why: impl Into<String>,
        options: Vec<QuestionOption>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: QuestionKind::Select,
            prompt: prompt.into(),
            why: why.into(),
            details: Vec::new(),
            options,
            default: None,
            state: Map::new(),
            format: TextFormat::Free,
        }
    }

    pub fn confirm(
        id: impl Into<String>,
        prompt: impl Into<String>,
        why: impl Into<String>,
        default: bool,
    ) -> Self {
        Self {
            id: id.into(),
            kind: QuestionKind::Confirm,
            prompt: prompt.into(),
            why: why.into(),
            details: Vec::new(),
            options: Vec::new(),
            default: Some(DefaultValue::Bool(default)),
            state: Map::new(),
            format: TextFormat::Free,
        }
    }

    pub fn with_details(mut self, details: &[&str]) -> Self {
        self.details = details.iter().map(|item| (*item).to_string()).collect();
        self
    }

    pub fn with_state(mut self, state: &Map<String, Value>) -> Self {
        self.state = state.clone();
        self
    }

    pub fn with_default_text(mut self, default: impl Into<String>) -> Self {
        self.default = Some(DefaultValue::Text(default.into()));
        self
    }

    pub fn with_port_format(mut self) -> Self {
        self.format = TextFormat::Port;
        self
    }
}

pub fn is_valid_port(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 5
        && !raw.starts_with('0')
        && raw.bytes().all(|byte| byte.is_ascii_digit())
        && raw
            .parse::<u32>()
            .is_ok_and(|port| (1..=65_535).contains(&port))
}

pub fn state_map(
    meta: &Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("name".to_string(), Value::String(meta.name.clone()));
    map.insert(
        "provider".to_string(),
        serde_json::to_value(meta.provider).expect("provider serializes"),
    );
    map.insert(
        "budget".to_string(),
        serde_json::to_value(meta.budget).expect("budget serializes"),
    );
    map.insert("region".to_string(), Value::String(meta.region.clone()));
    map.insert(
        "source".to_string(),
        serde_json::to_value(meta.source).expect("source serializes"),
    );
    map.insert("services".to_string(), Value::from(compute));
    map.insert("datastores".to_string(), Value::from(datastores));
    map.insert("storage".to_string(), Value::from(storage));
    map
}
