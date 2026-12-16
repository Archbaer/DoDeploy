use serde_json::{Map, Value};

use crate::ir::{Budget, ComputeKind, ComputeTarget, DatastoreEngine, ProviderId, StorageKind};

use super::question::{Question, QuestionOption, state_map};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetChoice {
    pub target: ComputeTarget,
    pub label: &'static str,
    pub hint: &'static str,
}

const TARGET_OPTIONS_WEB: [TargetChoice; 3] = [
    TargetChoice {
        target: ComputeTarget::Ec2,
        label: "EC2 box",
        hint: "$ — single VM running docker, cheapest, no HA",
    },
    TargetChoice {
        target: ComputeTarget::Apprunner,
        label: "App Runner",
        hint: "$$ — managed, web services only, needs a pushed image",
    },
    TargetChoice {
        target: ComputeTarget::Fargate,
        label: "ECS Fargate",
        hint: "$$$ — managed + ALB, production-grade",
    },
];

const TARGET_OPTIONS_WORKER: [TargetChoice; 2] = [
    TargetChoice {
        target: ComputeTarget::Ec2,
        label: "EC2 box",
        hint: "$ — single VM running docker, cheapest, no HA",
    },
    TargetChoice {
        target: ComputeTarget::Fargate,
        label: "ECS Fargate",
        hint: "$$$ — managed, no load balancer",
    },
];

pub fn kind_str(kind: ComputeKind) -> &'static str {
    match kind {
        ComputeKind::Web => "web",
        ComputeKind::Worker => "worker",
        ComputeKind::Cron => "cron",
        ComputeKind::Stateful => "stateful",
    }
}

pub fn parse_kind(raw: &str) -> Option<ComputeKind> {
    match raw {
        "web" => Some(ComputeKind::Web),
        "worker" => Some(ComputeKind::Worker),
        "cron" => Some(ComputeKind::Cron),
        "stateful" => Some(ComputeKind::Stateful),
        _ => None,
    }
}

pub fn engine_str(engine: DatastoreEngine) -> &'static str {
    match engine {
        DatastoreEngine::Postgres => "postgres",
        DatastoreEngine::Mysql => "mysql",
        DatastoreEngine::Redis => "redis",
        DatastoreEngine::Mongodb => "mongodb",
        DatastoreEngine::Other => "other",
    }
}

pub fn parse_engine(raw: &str) -> Option<DatastoreEngine> {
    match raw {
        "postgres" => Some(DatastoreEngine::Postgres),
        "mysql" => Some(DatastoreEngine::Mysql),
        "redis" => Some(DatastoreEngine::Redis),
        "mongodb" => Some(DatastoreEngine::Mongodb),
        "other" => Some(DatastoreEngine::Other),
        _ => None,
    }
}

pub fn target_str(target: ComputeTarget) -> &'static str {
    match target {
        ComputeTarget::Fargate => "fargate",
        ComputeTarget::Apprunner => "apprunner",
        ComputeTarget::Ec2 => "ec2",
    }
}

pub fn parse_target(raw: &str) -> Option<ComputeTarget> {
    match raw {
        "fargate" => Some(ComputeTarget::Fargate),
        "apprunner" => Some(ComputeTarget::Apprunner),
        "ec2" => Some(ComputeTarget::Ec2),
        _ => None,
    }
}

pub fn storage_kind_str(kind: StorageKind) -> &'static str {
    match kind {
        StorageKind::SharedVolume => "shared-volume",
        StorageKind::LocalVolume => "local-volume",
        StorageKind::StaticAssets => "static-assets",
        StorageKind::Uploads => "uploads",
    }
}

pub fn parse_storage_kind(raw: &str) -> Option<StorageKind> {
    match raw {
        "shared-volume" => Some(StorageKind::SharedVolume),
        "local-volume" => Some(StorageKind::LocalVolume),
        "static-assets" => Some(StorageKind::StaticAssets),
        "uploads" => Some(StorageKind::Uploads),
        _ => None,
    }
}

pub fn default_region(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Aws => "us-east-1",
        ProviderId::Gcp => "us-central1",
        ProviderId::Azure => "eastus",
    }
}

/// Return only implemented AWS targets compatible with the stated requirements.
pub fn eligible_targets(
    provider: ProviderId,
    kind: ComputeKind,
    public_ports: bool,
    image: Option<&str>,
) -> Vec<ComputeTarget> {
    if provider != ProviderId::Aws || kind == ComputeKind::Stateful {
        return Vec::new();
    }
    let mut targets = vec![ComputeTarget::Fargate, ComputeTarget::Ec2];
    let image = image.unwrap_or("");
    if kind == ComputeKind::Web
        && public_ports
        && (image.starts_with("public.ecr.aws/") || image.contains(".dkr.ecr."))
    {
        targets.push(ComputeTarget::Apprunner);
    }
    targets
}

fn budget_order(budget: Budget, mut options: Vec<TargetChoice>) -> Vec<TargetChoice> {
    let order: &[ComputeTarget] = match budget {
        Budget::Cheapest => &[
            ComputeTarget::Ec2,
            ComputeTarget::Apprunner,
            ComputeTarget::Fargate,
        ],
        Budget::Balanced => &[
            ComputeTarget::Apprunner,
            ComputeTarget::Fargate,
            ComputeTarget::Ec2,
        ],
        Budget::Production => &[
            ComputeTarget::Fargate,
            ComputeTarget::Apprunner,
            ComputeTarget::Ec2,
        ],
    };
    options.sort_by_key(|option| {
        order
            .iter()
            .position(|target| *target == option.target)
            .unwrap_or(usize::MAX)
    });
    options
}

pub fn compatible_targets(
    budget: Budget,
    provider: ProviderId,
    kind: ComputeKind,
    public_ports: bool,
    image: Option<&str>,
) -> Vec<TargetChoice> {
    let allowed = eligible_targets(provider, kind, public_ports, image);
    let pool: Vec<TargetChoice> = if kind == ComputeKind::Web {
        TARGET_OPTIONS_WEB.to_vec()
    } else {
        TARGET_OPTIONS_WORKER.to_vec()
    };
    let filtered = pool
        .into_iter()
        .filter(|choice| allowed.contains(&choice.target))
        .collect();
    budget_order(budget, filtered)
}

fn options_from(items: &[(&str, &str, &str)]) -> Vec<QuestionOption> {
    items
        .iter()
        .map(|(value, label, hint)| QuestionOption::hint(*value, *label, *hint))
        .collect()
}

fn provider_options() -> Vec<QuestionOption> {
    options_from(&[
        ("aws", "AWS", "ECS Fargate, RDS, ElastiCache, S3…"),
        (
            "gcp",
            "Google Cloud",
            "Cloud Run, Cloud SQL, Memorystore, GCS…",
        ),
        (
            "azure",
            "Azure",
            "Container Apps, Flexible Server, Blob storage…",
        ),
    ])
}

fn budget_options() -> Vec<QuestionOption> {
    options_from(&[
        (
            "cheapest",
            "Lowest cost",
            "$ — single VMs, no HA, dev/hobby",
        ),
        (
            "balanced",
            "Balanced",
            "$$ — managed where cheap, simple where possible",
        ),
        (
            "production",
            "Production-grade",
            "$$$ — managed services, load balancers, HA",
        ),
    ])
}

fn workload_options() -> Vec<QuestionOption> {
    options_from(&[
        ("containers", "Containers", "recommended for most workloads"),
        (
            "vms",
            "Virtual machines",
            "for stateful or legacy workloads",
        ),
    ])
}

fn kind_options() -> Vec<QuestionOption> {
    options_from(&[
        (
            "web",
            "Web (serves HTTP traffic)",
            "Exposes HTTP ports and can sit behind a load balancer",
        ),
        (
            "worker",
            "Worker (background jobs)",
            "Long-running background process without ingress",
        ),
        (
            "cron",
            "One-shot job",
            "Runs to completion once; no HTTP ingress",
        ),
        (
            "stateful",
            "Stateful / legacy workload",
            "Deferred: the renderer does not emit a ready stateful VM deployment",
        ),
    ])
}

fn image_options() -> Vec<QuestionOption> {
    options_from(&[
        (
            "pushed",
            "Image already pushed to a registry",
            "References an existing image URI (required for App Runner)",
        ),
        (
            "build",
            "Build from a local context (push remains deferred)",
            "Records buildContext; image build/push remains a TODO",
        ),
        (
            "unknown",
            "Image not chosen yet",
            "Leaves image selection deferred as a TODO",
        ),
    ])
}

fn engine_options() -> Vec<QuestionOption> {
    options_from(&[
        (
            "postgres",
            "PostgreSQL",
            "Managed relational database; port 5432",
        ),
        (
            "mysql",
            "MySQL / MariaDB",
            "Managed relational database; port 3306",
        ),
        ("redis", "Redis (cache)", "Managed cache; port 6379"),
        (
            "mongodb",
            "MongoDB",
            "Managed renderers in this build do not support it; choose external or revise engine",
        ),
    ])
}

fn storage_options() -> Vec<QuestionOption> {
    options_from(&[
        (
            "static-assets",
            "Static assets (frontend bundles, media)",
            "Creates object storage for static assets (S3/GCS/Blob)",
        ),
        (
            "uploads",
            "User uploads",
            "Creates object storage for user-uploaded files",
        ),
        (
            "both",
            "Both",
            "Creates both static asset and upload storage",
        ),
    ])
}

fn target_options(targets: &[TargetChoice]) -> Vec<QuestionOption> {
    targets
        .iter()
        .map(|choice| QuestionOption::hint(target_str(choice.target), choice.label, choice.hint))
        .collect()
}

fn state_for(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Map<String, Value> {
    state_map(meta, compute, datastores, storage)
}

pub fn question_provider(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "provider",
        "Target cloud provider?",
        "Chooses the Terraform provider/renderer and which cloud resources are emitted; determines the available runtime targets.",
        provider_options(),
    )
    .with_details(&[
        "AWS renders ECS Fargate/App Runner/EC2, RDS, ElastiCache and S3; GCP renders Cloud Run, Cloud SQL, Memorystore and GCS; Azure renders Container Apps, Flexible Server, Redis Cache and Blob storage; Key Vault references remain deferred TODOs.",
        "Skipped when --provider is supplied.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_budget(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "budget",
        "What matters most for this deployment?",
        "Orders cost and operational tradeoffs, provider sizing/HA rules, and AWS run-target choices (cheapest prefers EC2, balanced App Runner, production Fargate).",
        budget_options(),
    )
    .with_details(&[
        "cheapest: single VMs, no HA, dev/hobby.",
        "balanced: managed where cheap, simple where possible.",
        "production: managed services, load balancers, HA.",
        "Skipped when --budget is supplied.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_region(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::text(
        "region",
        "Region?",
        "Sets the cloud region for all generated provider resources and defaults.",
    )
    .with_details(&[
        "Defaults adapt to the provider: AWS us-east-1, GCP us-central1, Azure eastus.",
        "Leave blank to keep the shown default.",
    ])
    .with_default_text(meta.region.clone())
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_workload(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "workload",
        "What kind of workloads?",
        "Chooses whether services are collected as containers (web/worker/cron/stateful) or as virtual-machine stateful workloads.",
        workload_options(),
    )
    .with_details(&["Containers are recommended for most workloads; VMs are for stateful or legacy workloads and render as deferred stateful service entries."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_names(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::text(
        "service-names",
        "Service names (comma separated)?",
        "Creates compose-origin service entries for each listed name so the rest of the interview can size and target them.",
    )
    .with_details(&["Names are trimmed and blank items are ignored; each becomes a compute unit."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_type(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "service-type",
        "Service type?",
        "Sets the role for each named service, controlling runtime shape, port collection and AWS target eligibility.",
        kind_options(),
    )
    .with_details(&["Web services collect HTTP port intent; stateful services are deferred by the current renderers."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_add_service(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    default: bool,
) -> Question {
    Question::confirm(
        "add-service",
        "Add a service?",
        "Adds a compute unit to the generated Terraform; repeat until every web/worker/cron workload is defined.",
        default,
    )
    .with_details(&[
        "Each service records its role, image/build intent, ports, optional persistent volume and dependencies.",
        "At least one service is required before generation.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_name(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    duplicate: bool,
) -> Question {
    let prompt = if duplicate {
        "Name already used; enter a unique service name"
    } else {
        "Service name?"
    };
    Question::text(
        "service-name",
        prompt,
        "Becomes the compute unit name, resource labels and Terraform variable prefixes.",
    )
    .with_details(&[
        "Must be non-blank and unique across all services and datastores.",
        "Trailing whitespace is trimmed; duplicates and blanks are re-prompted.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_kind(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "service-kind",
        "Service role?",
        "Controls runtime resource shape, whether ports are collected, and which AWS run targets are compatible.",
        kind_options(),
    )
    .with_details(&[
        "Web services collect HTTP port intent and can use load balancers/App Runner.",
        "Stateful services are recorded with a deferred warning; workers map to Cloud Run jobs on GCP.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_image_kind(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::select(
        "service-image-kind",
        format!("Service \"{name}\" image?"),
        "Determines whether the service references an existing image URI, builds from a local context (push deferred), or leaves image selection deferred.",
        image_options(),
    )
    .with_details(&["App Runner requires a pushed ECR/public ECR image; build and unknown choices record deferred TODO diagnostics."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_image_value(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
    build: bool,
) -> Question {
    if build {
        Question::text(
            "service-image-value",
            format!("Build context for \"{name}\"?"),
            "Records the local build context directory in IR; building and pushing the image remains deferred.",
        )
        .with_details(&["The value is stored as buildContext and produces a TODO(dodeploy) deferred item until an image is supplied."])
        .with_state(&state_for(meta, compute, datastores, storage))
    } else {
        Question::text(
            "service-image-value",
            format!("Image URI for \"{name}\"?"),
            "Records the container image reference used by the service definition.",
        )
        .with_details(&[
            "Use a registry URI such as ghcr.io/org/app:tag or public.ecr.aws/.../.dkr.ecr... for App Runner eligibility.",
            "Blank leaves image selection deferred.",
        ])
        .with_state(&state_for(meta, compute, datastores, storage))
    }
}

pub fn question_service_public(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::confirm(
        "service-public",
        format!("Expose \"{name}\" to public HTTP traffic?"),
        "Creates a public ingress port and, on AWS, enables load balancer/App Runner target choices when compatible.",
        true,
    )
    .with_details(&[
        "Public ingress may add load balancer/ALB cost ($$$ on AWS) and opens HTTP access.",
        "Declining lets you optionally enter an internal container port instead.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_port(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
    invalid: bool,
) -> Question {
    let prompt = if invalid {
        "Invalid port; enter integer from 1 to 65535".to_string()
    } else {
        format!("Container HTTP port for \"{name}\"?")
    };
    Question::text(
        "service-port",
        prompt,
        "Sets the public container/host port used by the service, generated load balancer listener and ingress security group.",
    )
    .with_details(&[
        "Must be an integer from 1 to 65535 (no leading zeros or spaces).",
        "The same number is used for container and host ports on a public web service.",
    ])
    .with_port_format()
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_internal_port(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::text(
        "service-internal-port",
        format!("Container port for internal service \"{name}\" (blank if none)?"),
        "Optionally records a private container port for internal traffic; blank means no port is exposed.",
    )
    .with_details(&[
        "Valid integers 1-65535 are recorded as non-public tcp ports; other non-blank input is omitted with a warning.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_target(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
    compatible_prompt: bool,
    targets: &[TargetChoice],
) -> Question {
    let prompt = if compatible_prompt {
        format!("Service \"{name}\" — compatible run target?")
    } else {
        format!("Service \"{name}\" — run on?")
    };
    Question::select(
        "service-target",
        prompt,
        "Selects the AWS compute target for this service; options are filtered by role, public ports and image registry, then ordered by budget priority.",
        target_options(targets),
    )
    .with_details(&[
        "EC2 is the cheapest single VM, Fargate is managed production-grade, App Runner requires a public web service with a pushed ECR/public ECR image.",
        "The choice changes which compute Terraform resources are rendered (ec2.tf, apprunner.tf or ECS/Fargate in compute.tf).",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_persistent(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::confirm(
        "service-persistent",
        format!("Does \"{name}\" need persistent mounted storage?"),
        "Collects a shared-volume storage node and records that managed mounting is deferred.",
        false,
    )
    .with_details(&[
        "Persistent volumes render as deferred work; no managed EFS/Azure Files mount is emitted yet.",
        "A blank volume name defaults to \"<service>-data\".",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_volume_name(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::text(
        "service-volume-name",
        format!("Persistent volume name for \"{name}\"?"),
        "Names the shared-volume storage node and records the service in its sharedBy list; mounting remains deferred.",
    )
    .with_details(&["Leave blank to default to \"<service>-data\". Persistent storage produces a TODO(dodeploy) deferred item."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_datastore_add(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    default: bool,
) -> Question {
    Question::confirm(
        "datastore-add",
        "Add a datastore?",
        "Adds a managed or external datastore node to the IR and generated Terraform; repeat for databases and caches.",
        default,
    )
    .with_details(&[
        "Managed datastores emit provider database/cache resources; external ones only record a diagnostic reference.",
        "Managed MongoDB is unsupported by current renderers and is recorded as a warning.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_datastore_engine(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "datastore-engine",
        "Datastore engine?",
        "Selects the managed database/cache engine and its default connection port for security group rules.",
        engine_options(),
    )
    .with_details(&["Engines map to provider managed resources (RDS/Cloud SQL/Flexible Server, ElastiCache/Memorystore/Redis); MongoDB managed rendering is unsupported."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_datastore_name(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::text(
        "datastore-name",
        "Unique datastore name?",
        "Names the datastore resource and dependency target referenced by services.",
    )
    .with_details(&["Must be non-blank and unique across all services and datastores."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_datastore_version(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::text(
        "datastore-version",
        format!("Version for \"{name}\" (blank for provider default)?"),
        "Pins the engine version in IR and generated provider resources; blank uses the provider renderer's default version.",
    )
    .with_details(&["Enter a version such as 16 for PostgreSQL or 7 for Redis, or leave blank for the default."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_datastore_managed(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    engine: &str,
    name: &str,
) -> Question {
    Question::confirm(
        "datastore-managed",
        format!("Provision managed {engine} \"{name}\"?"),
        "Chooses whether a managed cloud database/cache resource is generated; external datastores emit no managed resource.",
        true,
    )
    .with_details(&[
        "Managed databases are usually the biggest cost line ($$$).",
        "Declining records an info diagnostic and expects you to inject the connection reference yourself.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_service_dependencies(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    name: &str,
) -> Question {
    Question::text(
        "service-dependencies",
        format!("Services/datastores used by \"{name}\" (comma-separated names, blank for none)?"),
        "Adds dependency edges that drive security group rules and service discovery in the network IR.",
    )
    .with_details(&[
        "Use names already collected as services or datastores; unknown names are omitted with a warning.",
        "Blank means no dependencies.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_public_ports(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::confirm(
        "public-ports",
        "Public ports detected — expose via load balancer / public ingress? ($$$ on AWS: ALB)",
        "Controls public ingress in the network IR and whether public ports stay public in generated resources.",
        true,
    )
    .with_details(&[
        "Declining marks all public ports internal and removes load balancer/ingress from the IR.",
        "Public ingress can add load balancer/ALB cost ($$$ on AWS).",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_need_database(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::confirm(
        "need-database",
        "Does your app need a database?",
        "Adds a datastore node to the IR and generated Terraform; declining produces no database resource.",
        true,
    )
    .with_details(&["Choosing yes asks for an engine and creates a detected=false datastore entry."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_database_engine(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "database-engine",
        "Which engine?",
        "Selects the engine for the newly requested database and its default connection port.",
        engine_options(),
    )
    .with_details(&[
        "The datastore is named after the engine when added from the compose interview.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_manage_datastore(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    engine: &str,
    name: &str,
) -> Question {
    Question::confirm(
        "manage-datastore",
        format!("Provision managed service for {engine} \"{name}\"? ($$$ — managed databases are usually the biggest cost line)"),
        "Keeps or removes each detected datastore from the generated Terraform.",
        true,
    )
    .with_details(&[
        "Declining removes the datastore from IR and records an info diagnostic; you must run it yourself and wire connection env vars manually.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_keep_volumes(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::confirm(
        "keep-volumes",
        "Named volumes detected — keep them in the plan? (persistent storage renders as deferred EFS/$$$ items)",
        "Controls whether detected named volumes stay as storage nodes in IR and deferred generation items.",
        true,
    )
    .with_details(&[
        "Declining removes shared/local volume nodes and records an info diagnostic per removed volume.",
        "Persistent volume mounting remains deferred and emits TODO items even when kept.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_storage_assets(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::confirm(
        "storage-assets",
        "Do you serve static assets or handle user uploads?",
        "Adds object storage nodes (S3/GCS/Blob) to the generated Terraform when yes.",
        false,
    )
    .with_details(&["Answering no leaves storage empty; answering yes asks whether you need static assets, uploads, or both."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_storage_kind(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
) -> Question {
    Question::select(
        "storage-kind",
        "What kind of storage?",
        "Chooses whether object storage is emitted for static assets, user uploads, or both.",
        storage_options(),
    )
    .with_details(&["Selecting both adds two storage nodes: static-assets and uploads."])
    .with_state(&state_for(meta, compute, datastores, storage))
}

pub fn question_final_review(
    meta: &crate::ir::Meta,
    compute: usize,
    datastores: usize,
    storage: usize,
    review: &str,
) -> Question {
    Question::confirm(
        "final-review",
        review,
        "Final checkpoint before rendering Terraform; declining cancels the interview without writing files.",
        true,
    )
    .with_details(&[
        "The review summarizes collected services, datastores, public ingress and deferred warnings.",
        "Confirm to continue into provider rules, render and write.",
    ])
    .with_state(&state_for(meta, compute, datastores, storage))
}
