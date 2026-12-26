use crate::hcl::quote;
use crate::ir::{
    ComputeKind, ComputeTarget, ComputeUnit, DatastoreEngine, Diagnostic, DiagnosticStage,
    ExecutionMode, ProjectIR, ProviderId, RenderResult,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Workload {
    Broker,
    Search,
}

fn detected_workload(unit: &ComputeUnit) -> Option<(Workload, &'static str)> {
    let image = unit.image.as_deref()?.trim();
    let image = image.split('@').next().unwrap_or(image);
    let last = image.rsplit('/').next().unwrap_or(image);
    let name = last.split(':').next().unwrap_or(last).to_ascii_lowercase();
    use Workload::{Broker, Search};
    Some(match name.as_str() {
        "rabbitmq" => (Broker, "RabbitMQ"),
        "kafka" | "cp-kafka" | "cp-server" | "kafka-native" => (Broker, "Kafka"),
        "redpanda" => (Broker, "Redpanda"),
        "nats" => (Broker, "NATS"),
        "activemq" | "activemq-classic" | "activemq-artemis" | "artemis" => (Broker, "ActiveMQ"),
        "mosquitto" => (Broker, "Mosquitto"),
        "pulsar" => (Broker, "Pulsar"),
        "opensearch" => (Search, "OpenSearch"),
        "elasticsearch" => (Search, "Elasticsearch"),
        "solr" => (Search, "Solr"),
        "meilisearch" => (Search, "Meilisearch"),
        "typesense" => (Search, "Typesense"),
        _ => return None,
    })
}

fn alternatives(provider: ProviderId, workload: Workload) -> &'static str {
    match (provider, workload) {
        (ProviderId::Aws, Workload::Broker) => {
            "Amazon MQ, Amazon MSK, Amazon SQS, or a separately managed broker with persistent storage"
        }
        (ProviderId::Gcp, Workload::Broker) => {
            "Google Pub/Sub or a separately managed broker with persistent storage"
        }
        (ProviderId::Azure, Workload::Broker) => {
            "Azure Service Bus, Azure Event Hubs, or a separately managed broker with persistent storage"
        }
        (ProviderId::Aws, Workload::Search) => {
            "Amazon OpenSearch Service or a separately managed search engine with persistent storage"
        }
        (ProviderId::Gcp, Workload::Search) => {
            "a managed external search service or a Compute Engine deployment with persistent disks"
        }
        (ProviderId::Azure, Workload::Search) => {
            "Azure AI Search or a separately managed search engine with persistent storage"
        }
    }
}

fn safe_message(message: String) -> String {
    message
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn todo(message: &str) -> String {
    format!("# TODO(dodeploy): {}", safe_message(message.to_string()))
}

fn append(result: &mut RenderResult, file: &str, message: String) {
    let message = safe_message(message);
    if let Some(content) = result.files.get_mut(file) {
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&todo(&message));
        content.push('\n');
    }
    result.diagnostics.push(Diagnostic::manual_requirement(
        DiagnosticStage::Render,
        message,
    ));
}

fn replace_section(result: &mut RenderResult, file: &str, section: &str, messages: Vec<String>) {
    let old = format!("# TODO(dodeploy): section \"{section}\" failed to render");
    let Some(content) = result.files.get_mut(file) else {
        return;
    };
    if !content.lines().any(|line| line == old) {
        return;
    }
    let replacement = messages
        .iter()
        .map(|message| todo(message))
        .collect::<Vec<_>>()
        .join("\n");
    let mut replaced = false;
    let lines: Vec<String> = content
        .split('\n')
        .map(|line| {
            if !replaced && line == old {
                replaced = true;
                replacement.clone()
            } else {
                line.to_string()
            }
        })
        .collect();
    *content = lines.join("\n");

    let prefix = format!("section \"{section}\" failed: ");
    result
        .diagnostics
        .retain(|diagnostic| !diagnostic.message.starts_with(&prefix));
    for message in messages {
        result.diagnostics.push(Diagnostic::manual_requirement(
            DiagnosticStage::Render,
            safe_message(message),
        ));
    }
}

/// Report workloads that require an external service or persistent storage.
pub(super) fn annotate(provider: ProviderId, ir: &ProjectIR, result: &mut RenderResult) {
    let mut stateful = Vec::new();
    for unit in ir
        .compute
        .iter()
        .filter(|unit| unit.kind == ComputeKind::Stateful)
    {
        let name = quote(&unit.name);
        let generated = provider == ProviderId::Aws
            && matches!(
                unit.target,
                Some(ComputeTarget::Ec2 | ComputeTarget::Apprunner)
            );
        let status = if generated {
            "the generated container has no persistent storage"
        } else {
            "no deployment was generated"
        };
        let host = match provider {
            ProviderId::Aws => "an EC2 instance with persistent EBS or EFS storage",
            ProviderId::Gcp => "a Compute Engine instance with persistent disks",
            ProviderId::Azure => "a virtual machine with persistent disks",
        };
        let alternative = detected_workload(unit)
            .map(|(kind, _)| alternatives(provider, kind))
            .unwrap_or("a managed service");
        stateful.push(format!(
            "stateful service {name}: {status}; deploy it on {host} or use {alternative}, configure backups, and update dependent services to use its endpoint"
        ));
    }
    if !stateful.is_empty() {
        replace_section(result, "compute.tf", "stateful", stateful);
    }

    for unit in &ir.compute {
        if unit.kind != ComputeKind::Stateful
            && let Some((kind, product)) = detected_workload(unit)
        {
            let category = match kind {
                Workload::Broker => "message broker",
                Workload::Search => "search engine",
            };
            append(
                result,
                "compute.tf",
                format!(
                    "service {}: {product} {category} is rendered as an ordinary container without persistent storage; before production, use {}, then update dependent services with the deployed endpoint",
                    quote(&unit.name),
                    alternatives(provider, kind)
                ),
            );
        }
        if provider != ProviderId::Gcp
            && let Some(execution) = unit.execution
        {
            let message = if unit.kind != ComputeKind::Worker {
                Some(format!(
                    "service {}: execution setting applies only to workers and was ignored",
                    quote(&unit.name)
                ))
            } else if execution == ExecutionMode::OneShot {
                Some(format!(
                    "service {}: one-shot execution was requested, but this provider generates a continuously running worker; configure a finite task manually",
                    quote(&unit.name)
                ))
            } else {
                None
            };
            if let Some(message) = message {
                if unit.kind == ComputeKind::Worker {
                    append(result, "compute.tf", message);
                } else {
                    result
                        .diagnostics
                        .push(Diagnostic::warning(DiagnosticStage::Render, message));
                }
            }
        }
    }

    if provider != ProviderId::Aws {
        for datastore in &ir.datastores {
            let name = quote(&datastore.name);
            let message = match (provider, datastore.engine) {
                (ProviderId::Gcp, DatastoreEngine::Mongodb) => format!(
                    "datastore {name}: MongoDB is not provisioned on GCP; create MongoDB Atlas, Firestore with MongoDB compatibility, or MongoDB on Compute Engine, configure network access and TLS, migrate data, and supply the connection through a sensitive Terraform variable"
                ),
                (ProviderId::Azure, DatastoreEngine::Mongodb) => format!(
                    "datastore {name}: MongoDB is not provisioned on Azure; create Azure Cosmos DB for MongoDB, MongoDB Atlas, or MongoDB on a virtual machine, configure network access and TLS, migrate data, and supply the connection through a sensitive Terraform variable"
                ),
                (_, DatastoreEngine::Other) => format!(
                    "datastore {name}: unsupported datastore engine; provision the datastore separately, configure network access, and supply its connection through a sensitive Terraform variable"
                ),
                _ => continue,
            };
            replace_section(
                result,
                "data.tf",
                &format!("datastore-{}", datastore.name),
                vec![message],
            );
        }
    }
}
