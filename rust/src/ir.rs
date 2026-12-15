use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    #[default]
    Aws,
    Gcp,
    Azure,
}

impl ProviderId {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "aws" => Some(Self::Aws),
            "gcp" => Some(Self::Gcp),
            "azure" => Some(Self::Azure),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aws => "aws",
            Self::Gcp => "gcp",
            Self::Azure => "azure",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Budget {
    Cheapest,
    #[default]
    Balanced,
    Production,
}

impl Budget {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cheapest" => Some(Self::Cheapest),
            "balanced" => Some(Self::Balanced),
            "production" => Some(Self::Production),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Compose,
    Interview,
    Mixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ComputeKind {
    #[default]
    Web,
    Worker,
    Cron,
    Stateful,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComputeTarget {
    Fargate,
    Apprunner,
    Ec2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Tcp,
    Udp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatastoreEngine {
    Postgres,
    Mysql,
    Redis,
    Mongodb,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StorageKind {
    SharedVolume,
    LocalVolume,
    StaticAssets,
    Uploads,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoadBalancer {
    Application,
    Network,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticStage {
    Compose,
    Spec,
    Parse,
    Normalize,
    Rules,
    Interview,
    Render,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecommendationSeverity {
    Info,
    Suggestion,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostTier {
    Free,
    Low,
    Medium,
    High,
}

fn default_region() -> String {
    "us-east-1".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    pub name: String,
    #[serde(default = "default_region")]
    pub region: String,
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub provider: ProviderId,
    #[serde(default)]
    pub budget: Budget,
}

impl Meta {
    pub fn new(name: impl Into<String>, source: Source) -> Self {
        Self {
            name: name.into(),
            region: "us-east-1".to_string(),
            source,
            provider: ProviderId::Aws,
            budget: Budget::Balanced,
        }
    }
}

fn default_protocol() -> Protocol {
    Protocol::Tcp
}

fn default_public() -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Port {
    pub container: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<u16>,
    #[serde(default = "default_protocol")]
    pub protocol: Protocol,
    #[serde(default = "default_public")]
    pub public: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Healthcheck {
    pub command: Vec<String>,
    pub interval_seconds: u32,
    pub timeout_seconds: u32,
    pub retries: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputeUnit {
    pub name: String,
    pub source: Source,
    pub kind: ComputeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<ComputeTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_context: Option<String>,
    #[serde(default)]
    pub ports: Vec<Port>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub env: IndexMap<String, String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub healthcheck: Option<Healthcheck>,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Datastore {
    pub name: String,
    pub engine: DatastoreEngine,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub detected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageNode {
    pub name: String,
    pub kind: StorageKind,
    pub source: Source,
    #[serde(default)]
    pub shared_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_gb: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityGroupRule {
    pub from: String,
    pub to: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkIR {
    pub vpc_cidr: String,
    pub availability_zones: u8,
    pub public_ingress: bool,
    pub load_balancer: LoadBalancer,
    pub service_discovery: bool,
    pub security_group_rules: Vec<SecurityGroupRule>,
}

impl Default for NetworkIR {
    fn default() -> Self {
        Self {
            vpc_cidr: "10.0.0.0/16".to_string(),
            availability_zones: 2,
            public_ingress: false,
            load_balancer: LoadBalancer::None,
            service_discovery: false,
            security_group_rules: Vec::new(),
        }
    }
}

impl NetworkIR {
    pub fn derive(
        compute: &[ComputeUnit],
        datastores: &[Datastore],
        storage: &[StorageNode],
    ) -> Self {
        let mut security_group_rules = Vec::new();
        for unit in compute {
            for dep in &unit.depends_on {
                let port = datastores
                    .iter()
                    .find(|item| item.name == *dep)
                    .and_then(|datastore| engine_port(datastore.engine))
                    .or_else(|| {
                        compute
                            .iter()
                            .find(|item| item.name == *dep)
                            .and_then(|item| item.ports.first())
                            .map(|port| port.container as u32)
                    });
                if let Some(port) = port.and_then(|p| u16::try_from(p).ok()) {
                    security_group_rules.push(SecurityGroupRule {
                        from: unit.name.clone(),
                        to: dep.clone(),
                        port,
                    });
                }
            }
        }
        let public_ingress = compute
            .iter()
            .any(|unit| unit.ports.iter().any(|port| port.public));
        Self {
            vpc_cidr: "10.0.0.0/16".to_string(),
            availability_zones: 2,
            public_ingress,
            load_balancer: if public_ingress {
                LoadBalancer::Application
            } else {
                LoadBalancer::None
            },
            service_discovery: compute.iter().any(|unit| !unit.depends_on.is_empty())
                || !storage.is_empty(),
            security_group_rules,
        }
    }
}

fn engine_port(engine: DatastoreEngine) -> Option<u32> {
    match engine {
        DatastoreEngine::Postgres => Some(5432),
        DatastoreEngine::Mysql => Some(3306),
        DatastoreEngine::Redis => Some(6379),
        DatastoreEngine::Mongodb => Some(27017),
        DatastoreEngine::Other => None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectIR {
    pub meta: Meta,
    #[serde(default)]
    pub compute: Vec<ComputeUnit>,
    #[serde(default)]
    pub datastores: Vec<Datastore>,
    #[serde(default)]
    pub storage: Vec<StorageNode>,
    #[serde(default)]
    pub network: NetworkIR,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub stage: DiagnosticStage,
    pub severity: DiagnosticSeverity,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
}

impl Diagnostic {
    pub fn error(stage: DiagnosticStage, message: impl Into<String>) -> Self {
        Self {
            stage,
            severity: DiagnosticSeverity::Error,
            message: message.into(),
            rule_id: None,
        }
    }

    pub fn warning(stage: DiagnosticStage, message: impl Into<String>) -> Self {
        Self {
            stage,
            severity: DiagnosticSeverity::Warning,
            message: message.into(),
            rule_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    pub rule_id: String,
    pub severity: RecommendationSeverity,
    pub message: String,
    pub rationale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_tier: Option<CostTier>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct RenderResult {
    pub files: IndexMap<String, String>,
    pub diagnostics: Vec<Diagnostic>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_meta_defaults_fill_missing_fields() {
        let ir: ProjectIR = serde_json::from_str(r#"{"meta":{"name":"demo"}}"#).unwrap();
        assert_eq!(ir.meta.name, "demo");
        assert_eq!(ir.meta.region, "us-east-1");
        assert_eq!(ir.meta.provider, ProviderId::Aws);
        assert_eq!(ir.meta.budget, Budget::Balanced);
        assert_eq!(ir.meta.source, Source::Compose);
        assert!(ir.compute.is_empty());
        assert!(ir.datastores.is_empty());
        assert!(ir.storage.is_empty());
        assert_eq!(ir.network, NetworkIR::default());
    }

    #[test]
    fn spec_meta_explicit_values_are_preserved() {
        let ir: ProjectIR = serde_json::from_str(
            r#"{"meta":{"name":"demo","region":"us-west-2","provider":"gcp","budget":"cheapest","source":"interview"}}"#,
        )
        .unwrap();
        assert_eq!(ir.meta.region, "us-west-2");
        assert_eq!(ir.meta.provider, ProviderId::Gcp);
        assert_eq!(ir.meta.budget, Budget::Cheapest);
        assert_eq!(ir.meta.source, Source::Interview);
    }
}
