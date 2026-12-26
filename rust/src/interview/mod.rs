use indexmap::IndexMap;

use crate::hcl::tf_name;
use crate::ir::{
    Budget, ComputeKind, ComputeTarget, ComputeUnit, Datastore, DatastoreEngine, Diagnostic,
    DiagnosticSeverity, DiagnosticStage, Meta, NetworkIR, Port, ProjectIR, Protocol, ProviderId,
    Source, StorageKind, StorageNode,
};

mod catalog;
mod driver;
mod human;
mod protocol;
mod question;

pub use catalog::{TargetChoice, compatible_targets, eligible_targets};
pub use driver::{
    InterviewDriver, InterviewError, RecordedPrompt, ScriptedDriver, ScriptedResponse,
};
pub use human::ClackDriver;
pub use protocol::{NdjsonDriver, error_event_json, question_event_json, result_event_json};
pub use question::{
    DefaultValue, Question, QuestionKind, QuestionOption, TextFormat, is_valid_port, state_map,
};

use catalog::{
    default_region, engine_str, kind_str, parse_engine, parse_kind, parse_storage_kind,
    parse_target, question_add_service, question_budget, question_database_engine,
    question_datastore_add, question_datastore_engine, question_datastore_managed,
    question_datastore_name, question_datastore_version, question_final_review,
    question_keep_volumes, question_manage_datastore, question_need_database, question_provider,
    question_public_ports, question_region, question_service_dependencies,
    question_service_image_kind, question_service_image_value, question_service_internal_port,
    question_service_kind, question_service_name, question_service_names,
    question_service_persistent, question_service_port, question_service_public,
    question_service_target, question_service_type, question_service_volume_name,
    question_storage_assets, question_storage_kind, question_workload, storage_kind_str,
    target_str,
};

#[allow(clippy::large_enum_variant)]
pub enum InterviewResult {
    Ok {
        value: ProjectIR,
        diagnostics: Vec<Diagnostic>,
    },
    Failed {
        diagnostics: Vec<Diagnostic>,
    },
}

fn invalid_choice(label: &str, value: &str) -> InterviewError {
    InterviewError::Failed(format!(
        "interview driver returned an unknown {label}: \"{value}\""
    ))
}

fn warning(message: impl Into<String>) -> Diagnostic {
    Diagnostic::warning(DiagnosticStage::Interview, message)
}

fn info(message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        stage: DiagnosticStage::Interview,
        severity: DiagnosticSeverity::Info,
        message: message.into(),
        rule_id: None,
    }
}

struct CollectedGreenfield {
    compute: Vec<ComputeUnit>,
    datastores: Vec<Datastore>,
    storage: Vec<StorageNode>,
}

fn name_collides(candidate: &str, used: &[String]) -> bool {
    let label = tf_name(candidate);
    used.iter()
        .any(|existing| existing == candidate || tf_name(existing) == label)
}

fn unique_name(base: &str, used: &[String]) -> String {
    if !name_collides(base, used) {
        return base.to_string();
    }
    let mut suffix = 2u32;
    loop {
        let candidate = format!("{base}-{suffix}");
        if !name_collides(&candidate, used) {
            return candidate;
        }
        suffix += 1;
    }
}

fn collect_used_names(
    compute: &[ComputeUnit],
    datastores: &[Datastore],
    storage: &[StorageNode],
) -> Vec<String> {
    compute
        .iter()
        .map(|unit| unit.name.clone())
        .chain(datastores.iter().map(|item| item.name.clone()))
        .chain(storage.iter().map(|node| node.name.clone()))
        .collect()
}

fn collect_greenfield(
    driver: &mut dyn InterviewDriver,
    meta: &Meta,
    existing_names: &[String],
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<CollectedGreenfield, InterviewError> {
    let mut compute: Vec<ComputeUnit> = Vec::new();
    let mut datastores: Vec<Datastore> = Vec::new();
    let mut storage: Vec<StorageNode> = Vec::new();
    let mut known_names: Vec<String> = Vec::new();
    let mut used_names: Vec<String> = existing_names.to_vec();

    loop {
        let add = driver.ask_confirm(&question_add_service(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            compute.is_empty(),
        ))?;
        if !add {
            break;
        }

        let mut raw_name = String::new();
        loop {
            let trimmed = raw_name.trim();
            if !trimmed.is_empty() && !name_collides(trimmed, &used_names) {
                break;
            }
            let duplicate = !used_names.is_empty() && !trimmed.is_empty();
            raw_name = driver.ask_text(&question_service_name(
                meta,
                compute.len(),
                datastores.len(),
                storage.len(),
                duplicate,
            ))?;
        }
        let name = raw_name.trim().to_string();
        known_names.push(name.clone());
        used_names.push(name.clone());

        let kind_raw = driver.ask_select(&question_service_kind(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        let kind =
            parse_kind(&kind_raw).ok_or_else(|| invalid_choice("service kind", &kind_raw))?;

        let image_kind = driver.ask_select(&question_service_image_kind(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            &name,
        ))?;
        let image_value = if image_kind == "unknown" {
            String::new()
        } else {
            driver.ask_text(&question_service_image_value(
                meta,
                compute.len(),
                datastores.len(),
                storage.len(),
                &name,
                image_kind == "build",
            ))?
        };
        let (image, build_context) = if image_kind == "build" {
            let trimmed = image_value.trim();
            if trimmed.is_empty() {
                (None, None)
            } else {
                (None, Some(trimmed.to_string()))
            }
        } else if !image_value.trim().is_empty() {
            (Some(image_value.trim().to_string()), None)
        } else {
            (None, None)
        };
        if image_kind != "pushed" || image_value.trim().is_empty() {
            diagnostics.push(warning(format!(
                "service \"{name}\" image build/push or image selection remains deferred"
            )));
        }

        let mut ports: Vec<Port> = Vec::new();
        if kind == ComputeKind::Web {
            let is_public = driver.ask_confirm(&question_service_public(
                meta,
                compute.len(),
                datastores.len(),
                storage.len(),
                &name,
            ))?;
            if is_public {
                let mut port_raw = String::new();
                loop {
                    let invalid = !port_raw.is_empty();
                    port_raw = driver.ask_text(&question_service_port(
                        meta,
                        compute.len(),
                        datastores.len(),
                        storage.len(),
                        &name,
                        invalid,
                    ))?;
                    if is_valid_port(&port_raw) {
                        break;
                    }
                }
                let port = port_raw
                    .parse::<u16>()
                    .map_err(|_| invalid_choice("port", &port_raw))?;
                ports.push(Port {
                    container: port,
                    host: Some(port),
                    protocol: Protocol::Tcp,
                    public: true,
                });
            } else {
                let raw_port = driver.ask_text(&question_service_internal_port(
                    meta,
                    compute.len(),
                    datastores.len(),
                    storage.len(),
                    &name,
                ))?;
                let trimmed = raw_port.trim();
                if !trimmed.is_empty() && is_valid_port(trimmed) {
                    let port = trimmed
                        .parse::<u16>()
                        .map_err(|_| invalid_choice("port", trimmed))?;
                    ports.push(Port {
                        container: port,
                        host: None,
                        protocol: Protocol::Tcp,
                        public: false,
                    });
                } else if !trimmed.is_empty() {
                    diagnostics.push(warning(format!("invalid port for \"{name}\" omitted")));
                }
            }
        }

        let mut target: Option<ComputeTarget> = None;
        if meta.provider == ProviderId::Aws && kind != ComputeKind::Stateful {
            let public_ports = ports.iter().any(|port| port.public);
            let targets = compatible_targets(
                meta.budget,
                meta.provider,
                kind,
                public_ports,
                image.as_deref(),
            );
            if targets.is_empty() {
                diagnostics.push(warning(format!(
                    "no implemented AWS target supports service \"{name}\" requirements; revise requirements before deployment"
                )));
            } else {
                let selected = driver.ask_select(&question_service_target(
                    meta,
                    compute.len(),
                    datastores.len(),
                    storage.len(),
                    &name,
                    true,
                    &targets,
                ))?;
                target = parse_target(&selected);
                if target.is_none() {
                    return Err(invalid_choice("compute target", &selected));
                }
            }
        } else if kind == ComputeKind::Stateful {
            diagnostics.push(warning(format!(
                "stateful service \"{name}\" is deferred; current renderer does not provide a ready stateful VM deployment"
            )));
        } else if meta.provider == ProviderId::Gcp && kind == ComputeKind::Worker {
            diagnostics.push(warning(format!(
                "worker \"{name}\" maps to a Cloud Run job; finite job execution is not a continuously running Compose worker"
            )));
        }

        let wants_storage = driver.ask_confirm(&question_service_persistent(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            &name,
        ))?;
        if wants_storage {
            let volume_name = loop {
                let raw_volume = driver.ask_text(&question_service_volume_name(
                    meta,
                    compute.len(),
                    datastores.len(),
                    storage.len(),
                    &name,
                ))?;
                let candidate = if raw_volume.trim().is_empty() {
                    format!("{name}-data")
                } else {
                    raw_volume.trim().to_string()
                };
                if !name_collides(&candidate, &used_names) {
                    break candidate;
                }
            };
            used_names.push(volume_name.clone());
            storage.push(StorageNode {
                name: volume_name,
                kind: StorageKind::SharedVolume,
                source: Source::Interview,
                shared_by: vec![name.clone()],
                size_gb: None,
            });
            diagnostics.push(warning(format!(
                "persistent volume for \"{name}\" remains deferred; no managed mount is emitted"
            )));
        }

        compute.push(ComputeUnit {
            name,
            source: Source::Interview,
            kind,
            target,
            image,
            build_context,
            ports,
            cpu: None,
            memory_mb: None,
            env: IndexMap::new(),
            secrets: Vec::new(),
            command: None,
            entrypoint: None,
            healthcheck: None,
            depends_on: Vec::new(),
            execution: None,
            secret_mounts: Vec::new(),
        });
    }

    while driver.ask_confirm(&question_datastore_add(
        meta,
        compute.len(),
        datastores.len(),
        storage.len(),
        datastores.is_empty(),
    ))? {
        let engine_raw = driver.ask_select(&question_datastore_engine(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        let engine =
            parse_engine(&engine_raw).ok_or_else(|| invalid_choice("engine", &engine_raw))?;

        let name = loop {
            let candidate = driver.ask_text(&question_datastore_name(
                meta,
                compute.len(),
                datastores.len(),
                storage.len(),
            ))?;
            let trimmed = candidate.trim();
            if !trimmed.is_empty() && !name_collides(trimmed, &used_names) {
                break trimmed.to_string();
            }
        };
        known_names.push(name.clone());
        used_names.push(name.clone());

        let raw_version = driver.ask_text(&question_datastore_version(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            &name,
        ))?;
        let version = raw_version.trim();
        let managed = driver.ask_confirm(&question_datastore_managed(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            engine_str(engine),
            &name,
        ))?;
        if !managed {
            diagnostics.push(info(format!(
                "datastore \"{name}\" is external; no managed resource emitted. Inject its connection reference into dependent services."
            )));
        } else if engine == DatastoreEngine::Mongodb {
            diagnostics.push(warning(format!(
                "managed {} datastore \"{name}\" unsupported by current provider renderers; choose external or revise engine",
                engine_str(engine)
            )));
        } else {
            datastores.push(Datastore {
                name,
                engine,
                version: if version.is_empty() {
                    None
                } else {
                    Some(version.to_string())
                },
                detected: false,
            });
        }
    }

    let dependency_names = known_names;
    for index in 0..compute.len() {
        let unit_name = compute[index].name.clone();
        let raw_dependencies = driver.ask_text(&question_service_dependencies(
            meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            &unit_name,
        ))?;
        let deps = raw_dependencies
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        let unknown = deps
            .iter()
            .filter(|dep| !dependency_names.contains(dep))
            .cloned()
            .collect::<Vec<_>>();
        if !unknown.is_empty() {
            diagnostics.push(warning(format!(
                "unknown dependencies for \"{unit_name}\" omitted: {}",
                unknown.join(", ")
            )));
        }
        let mut known = Vec::new();
        for dep in deps {
            if dependency_names.contains(&dep) && !known.contains(&dep) {
                known.push(dep);
            }
        }
        compute[index].depends_on = known;
    }

    Ok(CollectedGreenfield {
        compute,
        datastores,
        storage,
    })
}

fn validate_interview_ir(ir: &ProjectIR) -> Vec<String> {
    let mut issues = Vec::new();
    if ir.meta.name.is_empty() {
        issues.push("meta.name: must not be empty".to_string());
    }
    if ir.meta.region.is_empty() {
        issues.push("meta.region: must not be empty".to_string());
    }
    for (index, unit) in ir.compute.iter().enumerate() {
        if unit.name.is_empty() {
            issues.push(format!("compute.{index}.name: must not be empty"));
        }
        if unit
            .image
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            issues.push(format!("compute.{index}.image: must not be empty"));
        }
        if unit
            .build_context
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            issues.push(format!("compute.{index}.buildContext: must not be empty"));
        }
    }
    for (index, datastore) in ir.datastores.iter().enumerate() {
        if datastore.name.is_empty() {
            issues.push(format!("datastores.{index}.name: must not be empty"));
        }
    }
    for (index, node) in ir.storage.iter().enumerate() {
        if node.name.is_empty() {
            issues.push(format!("storage.{index}.name: must not be empty"));
        }
    }
    let entries = ir
        .compute
        .iter()
        .enumerate()
        .map(|(index, unit)| (format!("compute.{index}.name"), unit.name.as_str()))
        .chain(
            ir.datastores
                .iter()
                .enumerate()
                .map(|(index, item)| (format!("datastores.{index}.name"), item.name.as_str())),
        )
        .chain(
            ir.storage
                .iter()
                .enumerate()
                .map(|(index, node)| (format!("storage.{index}.name"), node.name.as_str())),
        );
    let mut seen: Vec<(String, String, String)> = Vec::new();
    for (path, name) in entries {
        if name.is_empty() {
            continue;
        }
        let label = tf_name(name);
        if let Some((existing_label, existing_name, existing_path)) =
            seen.iter().find(|(seen_label, _, _)| *seen_label == label)
        {
            if existing_name == name {
                issues.push(format!(
                    "{path}: duplicate name \"{name}\" already used by {existing_path}"
                ));
            } else {
                issues.push(format!(
                    "{path}: name \"{name}\" collides with {existing_path} \"{existing_name}\" — both sanitize to Terraform label \"{existing_label}\""
                ));
            }
        } else {
            seen.push((label, name.to_string(), path));
        }
    }
    issues
}

pub fn run_interview(
    ir: &ProjectIR,
    driver: &mut dyn InterviewDriver,
    provider: Option<ProviderId>,
    budget: Option<Budget>,
) -> Result<InterviewResult, InterviewError> {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut changed = false;
    let mut meta = ir.meta.clone();
    let mut compute = ir.compute.clone();
    let mut datastores = ir.datastores.clone();
    let mut storage = ir.storage.clone();
    let greenfield = compute.is_empty() && meta.source == Source::Interview;

    if let Some(provider) = provider {
        if meta.provider != provider {
            meta.provider = provider;
            changed = true;
        }
    } else if meta.source == Source::Interview {
        let selected = driver.ask_select(&question_provider(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        let provider =
            ProviderId::parse(&selected).ok_or_else(|| invalid_choice("provider", &selected))?;
        if meta.provider != provider {
            meta.provider = provider;
            changed = true;
        }
    }

    if meta.region == "us-east-1" && meta.provider != ProviderId::Aws {
        let region = default_region(meta.provider).to_string();
        if meta.region != region {
            meta.region = region;
            changed = true;
        }
    }

    if let Some(budget) = budget {
        if meta.budget != budget {
            meta.budget = budget;
            changed = true;
        }
    } else {
        let selected = driver.ask_select(&question_budget(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        let budget = Budget::parse(&selected).ok_or_else(|| invalid_choice("budget", &selected))?;
        if meta.budget != budget {
            meta.budget = budget;
            changed = true;
        }
    }

    let region = driver.ask_text(&question_region(
        &meta,
        compute.len(),
        datastores.len(),
        storage.len(),
    ))?;
    let trimmed_region = region.trim();
    if !trimmed_region.is_empty() && trimmed_region != meta.region {
        meta.region = trimmed_region.to_string();
        changed = true;
    }

    let mut used_names = collect_used_names(&compute, &datastores, &storage);
    if greenfield {
        let collected = collect_greenfield(driver, &meta, &used_names, &mut diagnostics)?;
        compute.extend(collected.compute);
        datastores.extend(collected.datastores);
        storage.extend(collected.storage);
        used_names = collect_used_names(&compute, &datastores, &storage);
        changed = true;
        if compute.is_empty() {
            let mut diagnostics = diagnostics;
            diagnostics.push(Diagnostic::error(
                DiagnosticStage::Interview,
                "add at least one service before generation",
            ));
            return Ok(InterviewResult::Failed { diagnostics });
        }
    } else if compute.is_empty() {
        let workload = driver.ask_select(&question_workload(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        let names = driver.ask_text(&question_service_names(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        let kind = if workload == "vms" {
            ComputeKind::Stateful
        } else {
            let selected = driver.ask_select(&question_service_type(
                &meta,
                compute.len(),
                datastores.len(),
                storage.len(),
            ))?;
            parse_kind(&selected).ok_or_else(|| invalid_choice("service kind", &selected))?
        };
        for name in names
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            if name_collides(name, &used_names) {
                let message = used_names
                    .iter()
                    .find(|existing| *existing == name || tf_name(existing) == tf_name(name))
                    .map(|existing| {
                        if existing == name {
                            format!("duplicate service name \"{name}\" ignored")
                        } else {
                            format!(
                                "service name \"{name}\" collides with existing name \"{existing}\" after Terraform sanitization; ignored"
                            )
                        }
                    })
                    .unwrap_or_else(|| format!("duplicate service name \"{name}\" ignored"));
                diagnostics.push(warning(message));
                continue;
            }
            used_names.push(name.to_string());
            compute.push(ComputeUnit {
                name: name.to_string(),
                source: Source::Interview,
                kind,
                target: None,
                image: None,
                build_context: None,
                ports: Vec::new(),
                cpu: None,
                memory_mb: None,
                env: IndexMap::new(),
                secrets: Vec::new(),
                command: None,
                entrypoint: None,
                healthcheck: None,
                depends_on: Vec::new(),
                execution: None,
                secret_mounts: Vec::new(),
            });
            changed = true;
        }
    }

    if !greenfield {
        for unit in &compute {
            if unit.kind == ComputeKind::Stateful {
                diagnostics.push(warning(format!(
                    "stateful service \"{}\" is deferred; current renderer does not provide a ready stateful VM deployment",
                    unit.name
                )));
            }
        }
    }

    if meta.provider == ProviderId::Aws {
        for index in 0..compute.len() {
            if compute[index].kind == ComputeKind::Stateful || compute[index].target.is_some() {
                continue;
            }
            let unit_name = compute[index].name.clone();
            let unit_kind = compute[index].kind;
            let public_ports = compute[index].ports.iter().any(|port| port.public);
            let image = compute[index].image.clone();
            let targets = compatible_targets(
                meta.budget,
                meta.provider,
                unit_kind,
                public_ports,
                image.as_deref(),
            );
            let selected = driver.ask_select(&question_service_target(
                &meta,
                compute.len(),
                datastores.len(),
                storage.len(),
                &unit_name,
                false,
                &targets,
            ))?;
            let target = parse_target(&selected)
                .ok_or_else(|| invalid_choice("compute target", &selected))?;
            if compute[index].target != Some(target) {
                compute[index].target = Some(target);
                changed = true;
            }
        }
    }

    if meta.provider == ProviderId::Gcp && !greenfield {
        for unit in &compute {
            if unit.kind == ComputeKind::Worker && unit.execution.is_none() {
                diagnostics.push(warning(format!(
                    "worker \"{}\" maps to a Cloud Run job; this is finite job execution, not a continuously running Compose worker",
                    unit.name
                )));
            }
        }
    }

    if compute
        .iter()
        .any(|unit| unit.ports.iter().any(|port| port.public))
    {
        let keep_public = driver.ask_confirm(&question_public_ports(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        if !keep_public {
            for unit in &mut compute {
                for port in &mut unit.ports {
                    port.public = false;
                }
                if meta.provider == ProviderId::Aws && unit.target == Some(ComputeTarget::Apprunner)
                {
                    unit.target = Some(ComputeTarget::Fargate);
                    diagnostics.push(info(format!(
                        "service \"{}\" App Runner requires public ingress; target changed to Fargate",
                        unit.name
                    )));
                }
            }
            changed = true;
        }
    }

    if greenfield {
        // Datastores were collected alongside per-service requirements above.
    } else if datastores.is_empty() {
        let needs_database = driver.ask_confirm(&question_need_database(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        if needs_database {
            let selected = driver.ask_select(&question_database_engine(
                &meta,
                compute.len(),
                datastores.len(),
                storage.len(),
            ))?;
            let engine =
                parse_engine(&selected).ok_or_else(|| invalid_choice("engine", &selected))?;
            let base_name = engine_str(engine).to_string();
            let datastore_name = unique_name(&base_name, &used_names);
            if datastore_name != base_name {
                diagnostics.push(warning(format!(
                    "datastore name \"{base_name}\" is already used; using \"{datastore_name}\" instead"
                )));
            }
            used_names.push(datastore_name.clone());
            datastores.push(Datastore {
                name: datastore_name,
                engine,
                version: None,
                detected: false,
            });
            changed = true;
        }
    } else {
        for index in (0..datastores.len()).rev() {
            let datastore = datastores[index].clone();
            let managed = driver.ask_confirm(&question_manage_datastore(
                &meta,
                compute.len(),
                datastores.len(),
                storage.len(),
                engine_str(datastore.engine),
                &datastore.name,
            ))?;
            if !managed {
                datastores.remove(index);
                diagnostics.push(info(format!(
                    "datastore \"{}\" skipped by user; run it yourself and wire connection env vars manually",
                    datastore.name
                )));
                changed = true;
            }
        }
    }

    let volume_nodes = storage
        .iter()
        .filter(|node| {
            matches!(
                node.kind,
                StorageKind::SharedVolume | StorageKind::LocalVolume
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    if !volume_nodes.is_empty() {
        let keep_volumes = driver.ask_confirm(&question_keep_volumes(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        if !keep_volumes {
            let removed_services = volume_nodes
                .iter()
                .flat_map(|node| node.shared_by.iter().cloned())
                .collect::<Vec<_>>();
            let removed_names = volume_nodes
                .iter()
                .map(|node| node.name.clone())
                .collect::<Vec<_>>();
            storage.retain(|node| {
                !matches!(
                    node.kind,
                    StorageKind::SharedVolume | StorageKind::LocalVolume
                )
            });
            diagnostics.retain(|diagnostic| {
                if diagnostic.stage != DiagnosticStage::Interview
                    || diagnostic.severity != DiagnosticSeverity::Warning
                    || !diagnostic.message.starts_with("persistent volume for \"")
                    || !diagnostic.message.contains("remains deferred")
                {
                    return true;
                }
                let mentions_service = removed_services
                    .iter()
                    .any(|service| diagnostic.message.contains(&format!("\"{service}\"")));
                let mentions_volume = removed_names
                    .iter()
                    .any(|name| diagnostic.message.contains(&format!("\"{name}\"")));
                !(mentions_service || mentions_volume)
            });
            for node in &volume_nodes {
                diagnostics.push(info(format!(
                    "volume \"{}\" skipped by user; re-add as EFS/azure files/etc if needed",
                    node.name
                )));
            }
            changed = true;
        }
    }

    used_names = collect_used_names(&compute, &datastores, &storage);
    if storage.is_empty() {
        let has_storage = driver.ask_confirm(&question_storage_assets(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
        ))?;
        if has_storage {
            let choice = driver.ask_select(&question_storage_kind(
                &meta,
                compute.len(),
                datastores.len(),
                storage.len(),
            ))?;
            let kinds = if choice == "both" {
                vec![StorageKind::StaticAssets, StorageKind::Uploads]
            } else {
                vec![
                    parse_storage_kind(&choice)
                        .ok_or_else(|| invalid_choice("storage kind", &choice))?,
                ]
            };
            for kind in kinds {
                let base_name = storage_kind_str(kind).to_string();
                let node_name = unique_name(&base_name, &used_names);
                if node_name != base_name {
                    diagnostics.push(warning(format!(
                        "storage name \"{base_name}\" is already used; using \"{node_name}\" instead"
                    )));
                }
                used_names.push(node_name.clone());
                storage.push(StorageNode {
                    name: node_name,
                    kind,
                    source: Source::Interview,
                    shared_by: Vec::new(),
                    size_gb: None,
                });
            }
            changed = true;
        }
    }

    let source = if changed && meta.source == Source::Compose {
        Source::Mixed
    } else {
        meta.source
    };
    meta.source = source;
    let network = NetworkIR::derive(&compute, &datastores, &storage);

    if greenfield {
        let services = compute
            .iter()
            .map(|unit| {
                let target = unit
                    .target
                    .map(|target| format!(", {}", target_str(target)))
                    .unwrap_or_default();
                format!("{} ({}{target})", unit.name, kind_str(unit.kind))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let databases = datastores
            .iter()
            .map(|item| {
                let version = item
                    .version
                    .as_ref()
                    .map(|version| format!(" {version}"))
                    .unwrap_or_default();
                format!("{} ({}{version})", item.name, engine_str(item.engine))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let databases = if databases.is_empty() {
            "none managed".to_string()
        } else {
            databases
        };
        let deferred = diagnostics
            .iter()
            .filter(|item| item.severity == DiagnosticSeverity::Warning)
            .map(|item| item.message.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        let deferred = if deferred.is_empty() {
            "none".to_string()
        } else {
            deferred
        };
        let review = format!(
            "Review configuration: services {services}; datastores {databases}; public ingress {}; deferred: {deferred}. Continue?",
            if network.public_ingress { "yes" } else { "no" }
        );
        let proceed = driver.ask_confirm(&question_final_review(
            &meta,
            compute.len(),
            datastores.len(),
            storage.len(),
            &review,
        ))?;
        if !proceed {
            return Ok(InterviewResult::Failed {
                diagnostics: vec![Diagnostic::error(
                    DiagnosticStage::Interview,
                    "interview cancelled at final review",
                )],
            });
        }
    }

    let value = ProjectIR {
        meta,
        compute,
        datastores,
        storage,
        network,
        datastore_contracts: Vec::new(),
        external_services: ir.external_services.clone(),
    };
    let issues = validate_interview_ir(&value);
    if !issues.is_empty() {
        let mut diagnostics = diagnostics;
        diagnostics.push(Diagnostic::error(
            DiagnosticStage::Interview,
            format!("interview result failed validation: {}", issues.join("; ")),
        ));
        return Ok(InterviewResult::Failed { diagnostics });
    }
    Ok(InterviewResult::Ok { value, diagnostics })
}

#[cfg(test)]
mod tests;
