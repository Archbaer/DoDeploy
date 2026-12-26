use super::*;

pub(super) struct ComposeFile {
    pub(super) name: Option<String>,
    pub(super) services: Vec<(String, ComposeService)>,
    pub(super) volumes: Option<IndexSet<String>>,
    pub(super) secrets: IndexSet<String>,
    pub(super) external_services: Vec<String>,
}

pub(super) struct ComposeService {
    pub(super) image: Option<String>,
    pub(super) build: Option<BuildSpec>,
    pub(super) ports: Vec<ComposePort>,
    pub(super) expose: Vec<ComposePort>,
    pub(super) labels: IndexMap<String, String>,
    pub(super) environment: IndexMap<String, String>,
    pub(super) volumes: Vec<ComposeVolume>,
    pub(super) depends_on: Vec<String>,
    pub(super) healthcheck: Option<HealthcheckSpec>,
    pub(super) command: Option<Argv>,
    pub(super) entrypoint: Option<Argv>,
    pub(super) profiles: Vec<String>,
    pub(super) deploy: Option<DeploySpec>,
    pub(super) additional_mounts: Vec<String>,
    pub(super) env_files: Vec<inputs::EnvFile>,
    pub(super) secret_mounts: Vec<crate::ir::SecretMount>,
    pub(super) custom_secret_permissions: bool,
    pub(super) networks: aliases::Networks,
}

pub(super) struct BuildSpec {
    pub(super) context: Option<String>,
}

pub(super) enum Argv {
    String(String),
    Array(Vec<String>),
}

pub(super) enum ComposePort {
    Short(String),
    Long {
        target: u16,
        published: Option<Published>,
        protocol: Option<String>,
        host_ip: Option<String>,
    },
}

pub(super) enum Published {
    Str(String),
    Num(f64),
}

pub(super) enum ComposeVolume {
    Short(String),
    Long {
        kind: Option<String>,
        source: Option<String>,
        target: String,
    },
}

pub(super) struct HealthcheckSpec {
    pub(super) test: Option<Argv>,
    pub(super) interval: Option<String>,
    pub(super) timeout: Option<String>,
    pub(super) retries: Option<f64>,
    pub(super) disable: Option<bool>,
}

pub(super) struct DeploySpec {
    pub(super) cpus: Option<CpuValue>,
    pub(super) memory: Option<String>,
}

pub(super) enum CpuValue {
    Str(String),
    Num(f64),
}
