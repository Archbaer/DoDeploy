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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionMode {
    Continuous,
    OneShot,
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Healthcheck {
    pub command: Vec<String>,
    pub interval_seconds: u32,
    pub timeout_seconds: u32,
    pub retries: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComputeUnit {
    pub name: String,
    pub source: Source,
    pub kind: ComputeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionMode>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_mounts: Vec<SecretMount>,
}

/// A Compose secret delivered to a file in the container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretMount {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Datastore {
    pub name: String,
    pub engine: DatastoreEngine,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub detected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecurityGroupRule {
    pub from: String,
    pub to: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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
        let names: Vec<String> = compute
            .iter()
            .map(|unit| unit.name.clone())
            .chain(datastores.iter().map(|item| item.name.clone()))
            .collect();
        let mut security_group_rules: Vec<SecurityGroupRule> = Vec::new();
        let mut seen_rules: IndexMap<(String, String, u16), ()> = IndexMap::new();
        for unit in compute {
            for dep in &unit.depends_on {
                let ports = dependency_ports(dep, compute, datastores);
                push_rules(&mut security_group_rules, &mut seen_rules, unit, dep, ports);
            }
            for reference in crate::topology::service_refs(&unit.env, &names) {
                if reference.service == unit.name {
                    continue;
                }
                let datastore = datastores
                    .iter()
                    .find(|item| item.name == reference.service);
                let ports = match datastore {
                    Some(datastore) => engine_port(datastore.engine)
                        .and_then(|port| u16::try_from(port).ok())
                        .into_iter()
                        .collect::<Vec<_>>(),
                    None => match reference.port {
                        Some(port) => vec![port],
                        None => compute
                            .iter()
                            .find(|item| item.name == reference.service)
                            .map(|item| item.ports.iter().map(|port| port.container).collect())
                            .unwrap_or_default(),
                    },
                };
                push_rules(
                    &mut security_group_rules,
                    &mut seen_rules,
                    unit,
                    &reference.service,
                    ports,
                );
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
                || !storage.is_empty()
                || compute.iter().any(|unit| {
                    unit.env.iter().any(|(key, value)| {
                        !unit.secrets.contains(key)
                            && crate::providers::connections::network_reference(key, value)
                                .is_some_and(|(host, _)| {
                                    host != unit.name
                                        && compute.iter().any(|target| target.name == host)
                                })
                    })
                }),
            security_group_rules,
        }
    }
}

fn dependency_ports(dep: &str, compute: &[ComputeUnit], datastores: &[Datastore]) -> Vec<u16> {
    if let Some(datastore) = datastores.iter().find(|item| item.name == dep) {
        return engine_port(datastore.engine)
            .and_then(|port| u16::try_from(port).ok())
            .into_iter()
            .collect();
    }
    compute
        .iter()
        .find(|item| item.name == dep)
        .map(unique_compute_ports)
        .unwrap_or_default()
}

fn unique_compute_ports(unit: &ComputeUnit) -> Vec<u16> {
    let mut ports = Vec::new();
    for port in &unit.ports {
        if !ports.contains(&port.container) {
            ports.push(port.container);
        }
    }
    ports
}

fn push_rules(
    rules: &mut Vec<SecurityGroupRule>,
    seen: &mut IndexMap<(String, String, u16), ()>,
    unit: &ComputeUnit,
    target: &str,
    ports: Vec<u16>,
) {
    for port in ports {
        let key = (unit.name.clone(), target.to_string(), port);
        if seen.insert(key, ()).is_none() {
            rules.push(SecurityGroupRule {
                from: unit.name.clone(),
                to: target.to_string(),
                port,
            });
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DatastoreContract {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datastore_contracts: Vec<DatastoreContract>,
    /// Services managed outside this project that may be referenced by dependencies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_services: Vec<String>,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Semantic validation for a `ProjectIR` (for example a spec supplied via the
/// CLI/MCP API). Returns one `path: message` entry per problem; an empty vector
/// means the IR is valid.
pub fn validate_ir(ir: &ProjectIR) -> Vec<String> {
    let mut errors = Vec::new();
    let mut seen_names: IndexMap<String, String> = IndexMap::new();

    if ir.meta.name.is_empty() {
        errors.push("meta.name: must not be empty".to_string());
    }
    if ir.meta.region.is_empty() {
        errors.push("meta.region: must not be empty".to_string());
    }

    for (index, unit) in ir.compute.iter().enumerate() {
        let base = format!("compute.{index}");
        if unit.name.is_empty() {
            errors.push(format!("{base}.name: must not be empty"));
        }
        record_name(
            &mut seen_names,
            &unit.name,
            &format!("{base}.name"),
            &mut errors,
        );
        if matches!(unit.source, Source::Mixed) {
            errors.push(format!("{base}.source: must be compose or interview"));
        }
        if let Some(image) = &unit.image
            && image.is_empty()
        {
            errors.push(format!("{base}.image: must not be empty"));
        }
        if let Some(context) = &unit.build_context
            && context.is_empty()
        {
            errors.push(format!("{base}.buildContext: must not be empty"));
        }
        for (port_index, port) in unit.ports.iter().enumerate() {
            let port_base = format!("{base}.ports.{port_index}");
            if !(1..=65535).contains(&port.container) {
                errors.push(format!(
                    "{port_base}.container: must be between 1 and 65535"
                ));
            }
            if let Some(host) = port.host
                && !(1..=65535).contains(&host)
            {
                errors.push(format!("{port_base}.host: must be between 1 and 65535"));
            }
        }
        if let Some(cpu) = unit.cpu
            && (!cpu.is_finite() || cpu <= 0.0)
        {
            errors.push(format!(
                "{base}.cpu: must be a finite number greater than 0"
            ));
        }
        if let Some(memory) = unit.memory_mb {
            if memory == 0 {
                errors.push(format!("{base}.memoryMb: must be greater than 0"));
            } else if memory > MAX_SAFE_INTEGER {
                errors.push(format!("{base}.memoryMb: must be <= {MAX_SAFE_INTEGER}"));
            }
        }
        if let Some(healthcheck) = &unit.healthcheck {
            let health_base = format!("{base}.healthcheck");
            if healthcheck.command.is_empty() {
                errors.push(format!("{health_base}.command: must not be empty"));
            }
            if healthcheck.interval_seconds == 0 {
                errors.push(format!(
                    "{health_base}.intervalSeconds: must be greater than 0"
                ));
            }
            if healthcheck.timeout_seconds == 0 {
                errors.push(format!(
                    "{health_base}.timeoutSeconds: must be greater than 0"
                ));
            }
            if healthcheck.retries == 0 {
                errors.push(format!("{health_base}.retries: must be at least 1"));
            }
        }
    }

    for (index, datastore) in ir.datastores.iter().enumerate() {
        let base = format!("datastores.{index}");
        if datastore.name.is_empty() {
            errors.push(format!("{base}.name: must not be empty"));
        }
        record_name(
            &mut seen_names,
            &datastore.name,
            &format!("{base}.name"),
            &mut errors,
        );
    }

    for (index, node) in ir.storage.iter().enumerate() {
        let base = format!("storage.{index}");
        if node.name.is_empty() {
            errors.push(format!("{base}.name: must not be empty"));
        }
        record_name(
            &mut seen_names,
            &node.name,
            &format!("{base}.name"),
            &mut errors,
        );
        if let Some(size) = node.size_gb {
            if size == 0 {
                errors.push(format!("{base}.sizeGb: must be greater than 0"));
            } else if size > MAX_SAFE_INTEGER {
                errors.push(format!("{base}.sizeGb: must be <= {MAX_SAFE_INTEGER}"));
            }
        }
    }

    for (index, contract) in ir.datastore_contracts.iter().enumerate() {
        let base = format!("datastoreContracts.{index}");
        if contract.name.is_empty() {
            errors.push(format!("{base}.name: must not be empty"));
        } else if !ir.datastores.iter().any(|item| item.name == contract.name) {
            errors.push(format!(
                "{base}.name: datastore \"{}\" is not declared",
                contract.name
            ));
        }
        if contract.username.as_deref() == Some("") {
            errors.push(format!("{base}.username: must not be empty"));
        }
        if contract.database.as_deref() == Some("") {
            errors.push(format!("{base}.database: must not be empty"));
        }
    }

    if !is_valid_ipv4_cidr(&ir.network.vpc_cidr) {
        errors.push("network.vpcCidr: must be a valid IPv4 CIDR, e.g. 10.0.0.0/16".to_string());
    }
    if !(1..=6).contains(&ir.network.availability_zones) {
        errors.push("network.availabilityZones: must be between 1 and 6".to_string());
    }
    for (index, rule) in ir.network.security_group_rules.iter().enumerate() {
        let base = format!("network.securityGroupRules.{index}");
        if rule.from.is_empty() {
            errors.push(format!("{base}.from: must not be empty"));
        }
        if rule.to.is_empty() {
            errors.push(format!("{base}.to: must not be empty"));
        }
        if !(1..=65535).contains(&rule.port) {
            errors.push(format!("{base}.port: must be between 1 and 65535"));
        }
    }

    errors
}

fn record_name(
    seen: &mut IndexMap<String, String>,
    name: &str,
    path: &str,
    errors: &mut Vec<String>,
) {
    if name.is_empty() {
        return;
    }
    if seen.contains_key(name) {
        errors.push(format!("{path}: duplicate name \"{name}\""));
    } else {
        seen.insert(name.to_string(), path.to_string());
    }
}

fn is_valid_ipv4_cidr(raw: &str) -> bool {
    let Some((address, prefix)) = raw.split_once('/') else {
        return false;
    };
    if prefix.is_empty() || prefix.len() > 2 || !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    if prefix.len() > 1 && prefix.starts_with('0') {
        return false;
    }
    let Ok(prefix) = prefix.parse::<u8>() else {
        return false;
    };
    if prefix > 32 {
        return false;
    }
    let octets: Vec<&str> = address.split('.').collect();
    if octets.len() != 4 {
        return false;
    }
    octets.iter().all(|octet| {
        if octet.is_empty() || octet.len() > 3 || !octet.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        if octet.len() > 1 && octet.starts_with('0') {
            return false;
        }
        octet
            .parse::<u16>()
            .map(|value| value <= 255)
            .unwrap_or(false)
    })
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

    /// Report work that an operator must complete before deploying.
    /// The diagnostic is included in the generation result's `deferred` list.
    pub fn manual_requirement(stage: DiagnosticStage, message: impl Into<String>) -> Self {
        Self {
            stage,
            severity: DiagnosticSeverity::Warning,
            message: message.into(),
            rule_id: Some("manual-requirement".to_string()),
        }
    }

    pub fn is_manual_requirement(&self) -> bool {
        self.rule_id
            .as_deref()
            .is_some_and(|id| id == "manual-requirement" || id.starts_with("manual."))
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

    fn sample_unit(name: &str) -> ComputeUnit {
        ComputeUnit {
            name: name.to_string(),
            source: Source::Compose,
            kind: ComputeKind::Web,
            target: None,
            image: Some("nginx:1.27".to_string()),
            build_context: None,
            ports: vec![Port {
                container: 80,
                host: Some(8080),
                protocol: Protocol::Tcp,
                public: true,
            }],
            cpu: Some(0.5),
            memory_mb: Some(512),
            env: IndexMap::new(),
            secrets: Vec::new(),
            command: None,
            entrypoint: None,
            healthcheck: Some(Healthcheck {
                command: vec!["CMD".to_string(), "true".to_string()],
                interval_seconds: 30,
                timeout_seconds: 5,
                retries: 3,
            }),
            depends_on: Vec::new(),
            execution: None,
            secret_mounts: Vec::new(),
        }
    }

    #[test]
    fn validate_ir_accepts_a_valid_project() {
        let mut ir: ProjectIR = serde_json::from_str(r#"{"meta":{"name":"demo"}}"#).unwrap();
        ir.compute.push(sample_unit("web"));
        ir.datastores.push(Datastore {
            name: "db".to_string(),
            engine: DatastoreEngine::Postgres,
            version: Some("16".to_string()),
            detected: true,
        });
        ir.storage.push(StorageNode {
            name: "uploads".to_string(),
            kind: StorageKind::SharedVolume,
            source: Source::Compose,
            shared_by: vec!["web".to_string()],
            size_gb: Some(5),
        });
        ir.network.security_group_rules.push(SecurityGroupRule {
            from: "web".to_string(),
            to: "db".to_string(),
            port: 5432,
        });
        assert!(validate_ir(&ir).is_empty(), "{:?}", validate_ir(&ir));
    }

    #[test]
    fn validate_ir_reports_empty_names_and_field_bounds() {
        let mut ir: ProjectIR = serde_json::from_str(r#"{"meta":{"name":"demo"}}"#).unwrap();
        ir.meta.name.clear();
        ir.meta.region.clear();
        let mut unit = sample_unit("");
        unit.source = Source::Mixed;
        unit.image = Some(String::new());
        unit.build_context = Some(String::new());
        unit.ports[0].container = 0;
        unit.ports[0].host = Some(0);
        unit.cpu = Some(f64::INFINITY);
        unit.memory_mb = Some(0);
        let healthcheck = unit.healthcheck.as_mut().unwrap();
        healthcheck.command.clear();
        healthcheck.interval_seconds = 0;
        healthcheck.timeout_seconds = 0;
        healthcheck.retries = 0;
        ir.compute.push(unit);
        ir.datastores.push(Datastore {
            name: String::new(),
            engine: DatastoreEngine::Redis,
            version: None,
            detected: true,
        });
        ir.storage.push(StorageNode {
            name: String::new(),
            kind: StorageKind::SharedVolume,
            source: Source::Compose,
            shared_by: Vec::new(),
            size_gb: Some(0),
        });
        ir.network.vpc_cidr = "999.0.0.0/16".to_string();
        ir.network.availability_zones = 7;
        ir.network.security_group_rules.push(SecurityGroupRule {
            from: String::new(),
            to: String::new(),
            port: 0,
        });

        let errors = validate_ir(&ir);
        for expected in [
            "meta.name: must not be empty",
            "meta.region: must not be empty",
            "compute.0.name: must not be empty",
            "compute.0.source: must be compose or interview",
            "compute.0.image: must not be empty",
            "compute.0.buildContext: must not be empty",
            "compute.0.ports.0.container: must be between 1 and 65535",
            "compute.0.ports.0.host: must be between 1 and 65535",
            "compute.0.memoryMb: must be greater than 0",
            "compute.0.healthcheck.command: must not be empty",
            "compute.0.healthcheck.intervalSeconds: must be greater than 0",
            "compute.0.healthcheck.timeoutSeconds: must be greater than 0",
            "compute.0.healthcheck.retries: must be at least 1",
            "datastores.0.name: must not be empty",
            "storage.0.name: must not be empty",
            "storage.0.sizeGb: must be greater than 0",
            "network.vpcCidr: must be a valid IPv4 CIDR, e.g. 10.0.0.0/16",
            "network.availabilityZones: must be between 1 and 6",
            "network.securityGroupRules.0.from: must not be empty",
            "network.securityGroupRules.0.to: must not be empty",
            "network.securityGroupRules.0.port: must be between 1 and 65535",
        ] {
            assert!(
                errors.contains(&expected.to_string()),
                "missing {expected:?} in {errors:?}"
            );
        }
        assert!(
            errors.contains(&"compute.0.cpu: must be a finite number greater than 0".to_string())
        );
    }

    #[test]
    fn validate_ir_rejects_non_finite_cpu_memory_and_duplicate_names() {
        let mut ir: ProjectIR = serde_json::from_str(r#"{"meta":{"name":"demo"}}"#).unwrap();
        let mut first = sample_unit("api");
        first.cpu = Some(f64::NAN);
        first.memory_mb = Some(9_007_199_254_740_992);
        let second = sample_unit("api");
        ir.compute.push(first);
        ir.compute.push(second);
        ir.datastores.push(Datastore {
            name: "api".to_string(),
            engine: DatastoreEngine::Postgres,
            version: None,
            detected: true,
        });
        ir.storage.push(StorageNode {
            name: "api".to_string(),
            kind: StorageKind::SharedVolume,
            source: Source::Compose,
            shared_by: Vec::new(),
            size_gb: None,
        });

        let errors = validate_ir(&ir);
        assert!(
            errors.contains(&"compute.0.cpu: must be a finite number greater than 0".to_string())
        );
        assert!(errors.contains(&"compute.0.memoryMb: must be <= 9007199254740991".to_string()));
        assert!(errors.contains(&"compute.1.name: duplicate name \"api\"".to_string()));
        assert!(errors.contains(&"datastores.0.name: duplicate name \"api\"".to_string()));
        assert!(errors.contains(&"storage.0.name: duplicate name \"api\"".to_string()));
    }

    #[test]
    fn cidr_validation_matches_ipv4_rules() {
        for valid in [
            "10.0.0.0/16",
            "0.0.0.0/0",
            "192.168.1.1/32",
            "255.255.255.255/24",
        ] {
            assert!(is_valid_ipv4_cidr(valid), "{valid}");
        }
        for invalid in [
            "",
            "10.0.0.0",
            "10.0.0.0/33",
            "10.0.0.0/-1",
            "999.0.0.0/16",
            "10.0.0/16",
            "10.0.0.0.0/16",
            "010.0.0.0/16",
            "10.0.0.0/08",
            "a.b.c.d/16",
        ] {
            assert!(!is_valid_ipv4_cidr(invalid), "{invalid}");
        }
    }
}
