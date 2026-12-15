use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapability {
    pub id: &'static str,
    pub targets: &'static [&'static str],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub schema_version: &'static str,
    pub command: &'static str,
    pub version: &'static str,
    pub providers: Vec<ProviderCapability>,
    pub budgets: &'static [&'static str],
    pub commands: &'static [&'static str],
}

pub fn manifest() -> Capabilities {
    Capabilities {
        schema_version: "1.0",
        command: "capabilities",
        version: env!("CARGO_PKG_VERSION"),
        providers: vec![
            ProviderCapability {
                id: "aws",
                targets: &["fargate", "apprunner", "ec2"],
            },
            ProviderCapability {
                id: "gcp",
                targets: &[],
            },
            ProviderCapability {
                id: "azure",
                targets: &[],
            },
        ],
        budgets: &["cheapest", "balanced", "production"],
        commands: &["analyze", "generate", "doctor", "capabilities", "mcp"],
    }
}

pub fn manifest_json() -> String {
    serde_json::to_string(&manifest()).expect("capabilities serialize")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_is_truthful_and_deterministic() {
        let first = manifest_json();
        let second = manifest_json();
        assert_eq!(first, second);
        assert!(!first.contains('\n'));

        let value: serde_json::Value = serde_json::from_str(&first).unwrap();
        assert_eq!(value["schemaVersion"], "1.0");
        assert_eq!(value["command"], "capabilities");
        assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            value["providers"],
            serde_json::json!([
                {"id": "aws", "targets": ["fargate", "apprunner", "ec2"]},
                {"id": "gcp", "targets": []},
                {"id": "azure", "targets": []}
            ])
        );
        assert_eq!(
            value["budgets"],
            serde_json::json!(["cheapest", "balanced", "production"])
        );
        assert_eq!(
            value["commands"],
            serde_json::json!(["analyze", "generate", "doctor", "capabilities", "mcp"])
        );
    }
}
