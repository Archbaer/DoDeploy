use std::fs;
use std::io::Cursor;

use super::*;
use crate::generate::{
    GenerateDriverOutcome, GenerateOptions, GenerateOutcome, generate_project_with_driver,
};
use crate::ir::{
    ComputeKind, ComputeTarget, ComputeUnit, DatastoreEngine, LoadBalancer, Meta, NetworkIR, Port,
    ProjectIR, Protocol, ProviderId, SecurityGroupRule, Source, StorageKind,
};
use crate::result::{CommandResult, CommandStatus};

fn interview_ir(name: &str) -> ProjectIR {
    ProjectIR {
        meta: Meta::new(name, Source::Interview),
        compute: Vec::new(),
        datastores: Vec::new(),
        storage: Vec::new(),
        network: NetworkIR::default(),
        datastore_contracts: Vec::new(),
        external_services: Vec::new(),
    }
}

fn compose_ir(name: &str) -> ProjectIR {
    ProjectIR {
        meta: Meta::new(name, Source::Compose),
        compute: Vec::new(),
        datastores: Vec::new(),
        storage: Vec::new(),
        network: NetworkIR::default(),
        datastore_contracts: Vec::new(),
        external_services: Vec::new(),
    }
}

fn compute_unit(name: &str, kind: ComputeKind) -> ComputeUnit {
    ComputeUnit {
        name: name.into(),
        source: Source::Compose,
        kind,
        target: None,
        image: Some("nginx".into()),
        build_context: None,
        ports: Vec::new(),
        cpu: None,
        memory_mb: None,
        env: Default::default(),
        secrets: Vec::new(),
        command: None,
        entrypoint: None,
        healthcheck: None,
        depends_on: Vec::new(),
        execution: None,
        secret_mounts: Vec::new(),
    }
}

fn scripted(responses: Vec<ScriptedResponse>) -> ScriptedDriver {
    ScriptedDriver::new(responses)
}

fn files_contains(dir: &std::path::Path, name: &str) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_str() == Some(name) && entry.path().is_file())
        })
        .unwrap_or(false)
}

#[test]
fn greenfield_collects_roles_images_ports_datastores_and_dependencies() {
    let mut driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "web".into(),
        "pushed".into(),
        "ghcr.io/acme/api:1".into(),
        true.into(),
        "8080".into(),
        "fargate".into(),
        false.into(),
        true.into(),
        "worker".into(),
        "worker".into(),
        "pushed".into(),
        "ghcr.io/acme/worker:1".into(),
        "fargate".into(),
        false.into(),
        false.into(),
        true.into(),
        "postgres".into(),
        "db".into(),
        "16".into(),
        true.into(),
        true.into(),
        "redis".into(),
        "cache".into(),
        "7".into(),
        true.into(),
        false.into(),
        "db, cache".into(),
        "db, cache".into(),
        true.into(),
        false.into(),
        true.into(),
    ]);
    let result = run_interview(&interview_ir("parity"), &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.compute.len(), 2);
    assert_eq!(value.compute[0].name, "api");
    assert_eq!(value.compute[0].kind, ComputeKind::Web);
    assert_eq!(
        value.compute[0].image.as_deref(),
        Some("ghcr.io/acme/api:1")
    );
    assert_eq!(value.compute[0].target, Some(ComputeTarget::Fargate));
    assert_eq!(value.compute[0].depends_on, vec!["db", "cache"]);
    assert_eq!(value.compute[0].ports.len(), 1);
    assert_eq!(value.compute[0].ports[0].container, 8080);
    assert!(value.compute[0].ports[0].public);
    assert_eq!(value.compute[1].name, "worker");
    assert_eq!(value.compute[1].kind, ComputeKind::Worker);
    assert_eq!(value.compute[1].target, Some(ComputeTarget::Fargate));
    assert_eq!(value.compute[1].depends_on, vec!["db", "cache"]);
    assert!(value.compute[1].ports.is_empty());

    let datastores = value
        .datastores
        .iter()
        .map(|item| (item.name.as_str(), item.engine, item.version.as_deref()))
        .collect::<Vec<_>>();
    assert_eq!(
        datastores,
        vec![
            ("db", DatastoreEngine::Postgres, Some("16")),
            ("cache", DatastoreEngine::Redis, Some("7")),
        ]
    );
    assert_eq!(
        value.network.security_group_rules,
        vec![
            SecurityGroupRule {
                from: "api".into(),
                to: "db".into(),
                port: 5432,
            },
            SecurityGroupRule {
                from: "api".into(),
                to: "cache".into(),
                port: 6379,
            },
            SecurityGroupRule {
                from: "worker".into(),
                to: "db".into(),
                port: 5432,
            },
            SecurityGroupRule {
                from: "worker".into(),
                to: "cache".into(),
                port: 6379,
            },
        ]
    );
    assert!(driver.exhausted());

    assert_eq!(driver.prompts.len(), driver.questions.len());
    for question in &driver.questions {
        assert!(!question.id.is_empty());
        assert!(!question.prompt.is_empty());
        assert!(!question.why.is_empty(), "missing why for {}", question.id);
        assert!(
            !question.details.is_empty(),
            "missing details for {}",
            question.id
        );
        assert!(
            !question.state.is_empty(),
            "missing state for {}",
            question.id
        );
        if question.kind == QuestionKind::Select {
            assert!(
                !question.options.is_empty(),
                "missing options for {}",
                question.id
            );
            assert!(
                question
                    .options
                    .iter()
                    .all(|option| option.hint.is_some() || option.description.is_some()),
                "missing option hint/description for {}",
                question.id
            );
        }
        if question.kind == QuestionKind::Confirm {
            assert!(
                matches!(question.default, Some(DefaultValue::Bool(_))),
                "missing confirm default for {}",
                question.id
            );
        }
    }
}

#[test]
fn greenfield_handles_build_external_datastore_and_object_storage() {
    let mut driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "worker".into(),
        "build".into(),
        "./api".into(),
        "fargate".into(),
        false.into(),
        false.into(),
        true.into(),
        "postgres".into(),
        "external-db".into(),
        "".into(),
        false.into(),
        true.into(),
        "redis".into(),
        "cache".into(),
        "7".into(),
        true.into(),
        false.into(),
        "external-db, cache".into(),
        true.into(),
        "both".into(),
        true.into(),
    ]);
    let result = run_interview(&interview_ir("store"), &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.compute[0].kind, ComputeKind::Worker);
    assert_eq!(value.compute[0].build_context.as_deref(), Some("./api"));
    assert_eq!(value.compute[0].image, None);
    assert_eq!(value.compute[0].depends_on, vec!["external-db", "cache"]);
    assert_eq!(value.datastores.len(), 1);
    assert_eq!(value.datastores[0].name, "cache");
    assert_eq!(value.datastores[0].engine, DatastoreEngine::Redis);
    assert_eq!(
        value
            .storage
            .iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>(),
        vec![StorageKind::StaticAssets, StorageKind::Uploads]
    );
    assert!(diagnostics.iter().any(|item| {
        item.message
            .contains("datastore \"external-db\" is external")
    }));
    assert!(
        diagnostics
            .iter()
            .any(|item| item.message.contains("image build/push"))
    );
    assert!(
        value
            .network
            .security_group_rules
            .contains(&SecurityGroupRule {
                from: "api".into(),
                to: "cache".into(),
                port: 6379,
            })
    );
    assert!(driver.exhausted());
}

#[test]
fn greenfield_keeps_persistent_volume_as_deferred_work() {
    let mut driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "worker".into(),
        "unknown".into(),
        "fargate".into(),
        true.into(),
        "uploads".into(),
        false.into(),
        false.into(),
        "".into(),
        true.into(),
        true.into(),
    ]);
    let result = run_interview(&interview_ir("volume"), &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.storage.len(), 1);
    assert_eq!(value.storage[0].name, "uploads");
    assert_eq!(value.storage[0].kind, StorageKind::SharedVolume);
    assert_eq!(value.storage[0].shared_by, vec!["api"]);
    assert!(
        diagnostics
            .iter()
            .any(|item| item.message.contains("no managed mount is emitted"))
    );
}

#[test]
fn compose_interview_fills_gaps_and_marks_source_mixed() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "eu-west-1".into(),
        "fargate".into(),
        false.into(),
        false.into(),
        true.into(),
        "static-assets".into(),
    ]);
    let mut ir = compose_ir("shop");
    ir.compute.push(ComputeUnit {
        name: "web".into(),
        source: Source::Compose,
        kind: ComputeKind::Web,
        target: None,
        image: Some("nginx".into()),
        build_context: None,
        ports: vec![Port {
            container: 80,
            host: Some(80),
            protocol: Protocol::Tcp,
            public: true,
        }],
        cpu: None,
        memory_mb: None,
        env: Default::default(),
        secrets: Vec::new(),
        command: None,
        entrypoint: None,
        healthcheck: None,
        depends_on: Vec::new(),
        execution: None,
        secret_mounts: Vec::new(),
    });
    let result = run_interview(&ir, &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.meta.source, Source::Mixed);
    assert_eq!(value.meta.region, "eu-west-1");
    assert!(value.datastores.is_empty());
    assert_eq!(value.storage.len(), 1);
    assert_eq!(value.storage[0].kind, StorageKind::StaticAssets);
    assert_eq!(value.storage[0].source, Source::Interview);
    assert!(!value.compute[0].ports[0].public);
    assert_eq!(value.network.load_balancer, LoadBalancer::None);
    assert!(driver.exhausted());
}

#[test]
fn compose_interview_keeps_source_compose_when_nothing_changes() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "  us-east-1  ".into(),
        true.into(),
        false.into(),
        false.into(),
    ]);
    let mut ir = compose_ir("shop");
    ir.compute.push(ComputeUnit {
        name: "web".into(),
        source: Source::Compose,
        kind: ComputeKind::Web,
        target: Some(ComputeTarget::Fargate),
        image: Some("nginx".into()),
        build_context: None,
        ports: vec![Port {
            container: 80,
            host: Some(80),
            protocol: Protocol::Tcp,
            public: true,
        }],
        cpu: None,
        memory_mb: None,
        env: Default::default(),
        secrets: Vec::new(),
        command: None,
        entrypoint: None,
        healthcheck: None,
        depends_on: Vec::new(),
        execution: None,
        secret_mounts: Vec::new(),
    });
    let result = run_interview(&ir, &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.meta.source, Source::Compose);
    assert_eq!(value.meta.region, "us-east-1");
    assert!(value.compute[0].ports[0].public);
    assert!(driver.exhausted());
}

#[test]
fn compose_interview_marks_source_mixed_when_target_changes() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "us-east-1".into(),
        "fargate".into(),
        true.into(),
        false.into(),
        false.into(),
    ]);
    let mut ir = compose_ir("shop");
    ir.compute.push(ComputeUnit {
        name: "web".into(),
        source: Source::Compose,
        kind: ComputeKind::Web,
        target: None,
        image: Some("nginx".into()),
        build_context: None,
        ports: vec![Port {
            container: 80,
            host: Some(80),
            protocol: Protocol::Tcp,
            public: true,
        }],
        cpu: None,
        memory_mb: None,
        env: Default::default(),
        secrets: Vec::new(),
        command: None,
        entrypoint: None,
        healthcheck: None,
        depends_on: Vec::new(),
        execution: None,
        secret_mounts: Vec::new(),
    });
    let result = run_interview(&ir, &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.meta.source, Source::Mixed);
    assert_eq!(value.compute[0].target, Some(ComputeTarget::Fargate));
    assert!(driver.exhausted());
}

#[test]
fn compose_interview_drops_declined_managed_datastore() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "us-east-1".into(),
        "fargate".into(),
        true.into(),
        false.into(),
        false.into(),
    ]);
    let mut ir = compose_ir("shop");
    ir.compute.push(ComputeUnit {
        name: "web".into(),
        source: Source::Compose,
        kind: ComputeKind::Web,
        target: None,
        image: Some("nginx".into()),
        build_context: None,
        ports: vec![Port {
            container: 80,
            host: Some(80),
            protocol: Protocol::Tcp,
            public: true,
        }],
        cpu: None,
        memory_mb: None,
        env: Default::default(),
        secrets: Vec::new(),
        command: None,
        entrypoint: None,
        healthcheck: None,
        depends_on: Vec::new(),
        execution: None,
        secret_mounts: Vec::new(),
    });
    ir.datastores.push(crate::ir::Datastore {
        name: "db".into(),
        engine: DatastoreEngine::Postgres,
        version: None,
        detected: true,
    });
    let result = run_interview(&ir, &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert!(value.datastores.is_empty());
    assert!(diagnostics.iter().any(|item| item.message.contains("db")));
}

#[test]
fn invalid_port_is_reprompted_and_metadata_is_preserved() {
    let mut driver = scripted(vec![
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "web".into(),
        "pushed".into(),
        "ghcr.io/acme/api:1".into(),
        true.into(),
        "0".into(),
        "8080".into(),
        "fargate".into(),
        false.into(),
        false.into(),
        false.into(),
        "".into(),
        true.into(),
        false.into(),
        true.into(),
    ]);
    let result = run_interview(
        &interview_ir("demo"),
        &mut driver,
        Some(ProviderId::Aws),
        Some(Budget::Balanced),
    )
    .unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.compute[0].ports[0].container, 8080);
    assert!(
        driver
            .prompts
            .iter()
            .any(|prompt| prompt.message == "Invalid port; enter integer from 1 to 65535")
    );
    assert!(
        driver
            .prompts
            .iter()
            .all(|prompt| prompt.id != "provider" && prompt.id != "budget")
    );
    assert!(driver.exhausted());
}

#[test]
fn scripted_driver_validates_offered_select_values() {
    let question = Question::select(
        "provider",
        "Target cloud provider?",
        "why",
        vec![QuestionOption::hint("aws", "AWS", "hint")],
    );
    let mut driver = scripted(vec!["gcp".into()]);
    let error = driver.ask_select(&question).unwrap_err();
    assert!(matches!(
        error,
        InterviewError::Failed(ref message) if message.contains("was not offered")
    ));

    let confirm = Question::confirm("public-ports", "Keep public ports?", "why", true);
    let mut empty_driver = scripted(vec![]);
    let error = empty_driver.ask_confirm(&confirm).unwrap_err();
    assert!(matches!(
        error,
        InterviewError::Failed(ref message) if message.contains("no scripted response left for confirm")
    ));
}

#[test]
fn generate_rejects_empty_project_name_before_interview() {
    for project_name in ["", "   "] {
        let mut driver = scripted(vec![]);
        let options = GenerateOptions {
            compose_path: None,
            spec_path: None,
            provider: None,
            budget: None,
            project_name: Some(project_name),
            out_dir: "unused",
            interview: true,
            preview: false,
        };
        match generate_project_with_driver(&options, Some(&mut driver)) {
            GenerateDriverOutcome::Outcome(GenerateOutcome::Error { diagnostics, .. }) => {
                assert!(
                    diagnostics[0]
                        .message
                        .contains("project name must not be empty")
                );
            }
            _ => panic!("expected empty project name error"),
        }
        assert!(driver.prompts.is_empty());
    }
}

#[test]
fn compose_interview_via_generate_skips_provider_budget_and_previews() {
    let compose_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/compose/fixtures/web-worker-db-volume.yaml"
    );
    let mut driver = scripted(vec![
        "us-east-1".into(),
        "fargate".into(),
        "fargate".into(),
        true.into(),
        true.into(),
        true.into(),
    ]);
    let options = GenerateOptions {
        compose_path: Some(compose_path),
        spec_path: None,
        provider: Some(ProviderId::Aws),
        budget: Some(Budget::Balanced),
        project_name: None,
        out_dir: "unused",
        interview: true,
        preview: true,
    };
    match generate_project_with_driver(&options, Some(&mut driver)) {
        GenerateDriverOutcome::Outcome(GenerateOutcome::Success {
            provider, preview, ..
        }) => {
            assert_eq!(provider, ProviderId::Aws);
            let preview = preview.expect("preview files");
            assert!(preview.contains_key("compute.tf"));
            assert!(preview.contains_key("data.tf"));
        }
        _ => panic!("expected preview success"),
    }
    assert!(driver.exhausted());
    assert!(
        driver
            .prompts
            .iter()
            .all(|prompt| prompt.id != "provider" && prompt.id != "budget")
    );
    assert_eq!(
        driver.prompts.first().map(|prompt| prompt.id.as_str()),
        Some("region")
    );
}

#[test]
fn generate_greenfield_journey_writes_files_with_scripted_driver() {
    let out_dir = std::env::temp_dir().join(format!(
        "dodeploy-interview-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut driver = scripted(vec![
        "us-east-1".into(),
        true.into(),
        "web".into(),
        "web".into(),
        "pushed".into(),
        "public.ecr.aws/example/web:1".into(),
        true.into(),
        "8080".into(),
        "ec2".into(),
        false.into(),
        false.into(),
        false.into(),
        "".into(),
        true.into(),
        false.into(),
        true.into(),
    ]);
    let options = GenerateOptions {
        compose_path: None,
        spec_path: None,
        provider: Some(ProviderId::Aws),
        budget: Some(Budget::Cheapest),
        project_name: Some("demo"),
        out_dir: out_dir.to_str().unwrap(),
        interview: true,
        preview: false,
    };
    match generate_project_with_driver(&options, Some(&mut driver)) {
        GenerateDriverOutcome::Outcome(GenerateOutcome::Success { files_written, .. }) => {
            assert!(files_written.contains(&"compute.tf".to_string()));
        }
        _ => panic!("expected generated files"),
    }
    assert!(driver.exhausted());
    assert!(files_contains(&out_dir, "ec2.tf"));
    assert!(
        !fs::read_to_string(out_dir.join("compute.tf"))
            .unwrap()
            .contains("aws_ecs_cluster")
    );
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn ndjson_protocol_transcript_validates_and_repeats_invalid_answers() {
    let input = [
        r#"{"type":"answer","id":"provider","value":"oracle"}"#,
        r#"{"type":"answer","id":"provider","value":"aws"}"#,
        r#"{"type":"answer","id":"budget","value":"balanced"}"#,
        r#"{"type":"answer","id":"region","value":"us-east-1"}"#,
        r#"{"type":"answer","id":"add-service","value":true}"#,
        r#"{"type":"answer","id":"service-name","value":"api"}"#,
        r#"{"type":"answer","id":"service-kind","value":"web"}"#,
        r#"{"type":"answer","id":"service-image-kind","value":"pushed"}"#,
        r#"{"type":"answer","id":"service-image-value","value":"ghcr.io/acme/api:1"}"#,
        r#"{"type":"answer","id":"service-public","value":true}"#,
        r#"{"type":"answer","id":"service-port","value":"99999"}"#,
        r#"{"type":"answer","id":"service-port","value":"8080"}"#,
        r#"{"type":"answer","id":"service-target","value":"fargate"}"#,
        r#"{"type":"answer","id":"service-persistent","value":false}"#,
        r#"{"type":"answer","id":"add-service","value":false}"#,
        r#"{"type":"answer","id":"datastore-add","value":false}"#,
        r#"{"type":"answer","id":"service-dependencies","value":""}"#,
        r#"{"type":"answer","id":"public-ports","value":true}"#,
        r#"{"type":"answer","id":"storage-assets","value":false}"#,
        r#"{"type":"answer","id":"final-review","value":true}"#,
    ]
    .join("\n")
        + "\n";
    let mut output = Vec::new();
    let result = {
        let mut driver = NdjsonDriver::new(Cursor::new(input.into_bytes()), &mut output);
        run_interview(&interview_ir("demo"), &mut driver, None, None).unwrap()
    };
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful protocol interview");
    };
    assert_eq!(value.compute[0].ports[0].container, 8080);
    assert_eq!(value.compute[0].target, Some(ComputeTarget::Fargate));

    let lines = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 22);
    assert!(
        lines
            .iter()
            .all(|event| event.get("type").and_then(|value| value.as_str()).is_some())
    );

    let errors = lines
        .iter()
        .filter(|event| event["type"] == "error")
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 2);
    assert_eq!(errors[0]["code"], "interview.invalid_answer");
    assert_eq!(errors[0]["id"], "provider");
    assert!(
        errors[0]["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    assert!(
        errors[0]["hint"]
            .as_str()
            .is_some_and(|hint| !hint.is_empty())
    );
    assert_eq!(errors[1]["id"], "service-port");

    for (index, event) in lines.iter().enumerate() {
        if event["type"] == "error" {
            let next = &lines[index + 1];
            assert_eq!(next["type"], "question");
            assert_eq!(next["id"], event["id"]);
        }
    }

    let first_question = &lines[0];
    assert_eq!(first_question["type"], "question");
    assert_eq!(first_question["id"], "provider");
    assert_eq!(first_question["kind"], "select");
    assert!(
        first_question["why"]
            .as_str()
            .is_some_and(|why| !why.is_empty())
    );
    assert!(
        first_question["details"]
            .as_array()
            .is_some_and(|details| !details.is_empty())
    );
    assert_eq!(first_question["options"][0]["value"], "aws");
    assert!(first_question["options"][0]["hint"].is_string());
    assert!(first_question["state"].is_object());
    assert!(first_question.get("format").is_none());

    let confirm = lines
        .iter()
        .find(|event| event["type"] == "question" && event["id"] == "service-public")
        .unwrap();
    assert_eq!(confirm["default"], serde_json::Value::Bool(true));

    let region = lines
        .iter()
        .find(|event| event["type"] == "question" && event["id"] == "region")
        .unwrap();
    assert_eq!(region["default"], "us-east-1");

    let mut result_event =
        CommandResult::new("generate", CommandStatus::Success).with_provider(Some(ProviderId::Aws));
    result_event.files = vec!["compute.tf".into()];
    let result_line = result_event_json(&result_event);
    let parsed: serde_json::Value = serde_json::from_str(&result_line).unwrap();
    assert_eq!(parsed["type"], "result");
    assert_eq!(parsed["schemaVersion"], "1.0");
    assert_eq!(parsed["command"], "generate");
    assert_eq!(parsed["status"], "success");
    assert_eq!(parsed["provider"], "aws");
    assert_eq!(parsed["files"][0], "compute.tf");
}

#[test]
fn ndjson_protocol_eof_emits_structured_error() {
    let mut output = Vec::new();
    let error = {
        let mut driver = NdjsonDriver::new(Cursor::new(Vec::new()), &mut output);
        let question = Question::text("region", "Region?", "why")
            .with_details(&["detail"])
            .with_state(&state_map(&Meta::new("demo", Source::Interview), 0, 0, 0));
        driver.ask_text(&question).unwrap_err()
    };
    assert!(matches!(
        error,
        InterviewError::Failed(ref message) if message.contains("unexpected end of input")
    ));
    let lines = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["type"], "question");
    assert_eq!(lines[1]["type"], "error");
    assert_eq!(lines[1]["id"], "region");
    assert_eq!(lines[1]["code"], "interview.eof");
}

#[test]
fn greenfield_apprunner_downgrades_when_public_ports_declined() {
    let mut driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "web".into(),
        "pushed".into(),
        "public.ecr.aws/example/api:1".into(),
        true.into(),
        "8080".into(),
        "apprunner".into(),
        false.into(),
        false.into(),
        false.into(),
        "".into(),
        false.into(),
        false.into(),
        true.into(),
    ]);
    let options = GenerateOptions {
        compose_path: None,
        spec_path: None,
        provider: None,
        budget: None,
        project_name: Some("demo"),
        out_dir: "unused",
        interview: true,
        preview: true,
    };
    match generate_project_with_driver(&options, Some(&mut driver)) {
        GenerateDriverOutcome::Outcome(GenerateOutcome::Success { preview, .. }) => {
            let preview = preview.expect("preview files");
            assert!(!preview.contains_key("apprunner.tf"));
            for content in preview.values() {
                assert!(!content.contains("aws_apprunner_service"));
                assert!(!content.contains("service_url"));
            }
        }
        _ => panic!("expected preview success"),
    }
    let final_review = driver
        .questions
        .iter()
        .find(|question| question.id == "final-review")
        .expect("final review prompt");
    assert!(final_review.prompt.contains("api (web, fargate)"));
    assert!(final_review.prompt.contains("public ingress no"));
    assert!(!final_review.prompt.contains("apprunner"));
    assert!(driver.exhausted());
}

#[test]
fn greenfield_build_context_is_trimmed_and_blank_is_deferred() {
    let mut trimmed_driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "worker".into(),
        "build".into(),
        "  ./api  ".into(),
        "fargate".into(),
        false.into(),
        false.into(),
        false.into(),
        "".into(),
        false.into(),
        true.into(),
    ]);
    let result = run_interview(&interview_ir("trimmed"), &mut trimmed_driver, None, None).unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.compute[0].build_context.as_deref(), Some("./api"));

    let mut blank_driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "worker".into(),
        "build".into(),
        "   ".into(),
        "fargate".into(),
        false.into(),
        false.into(),
        false.into(),
        "".into(),
        false.into(),
        true.into(),
    ]);
    let result = run_interview(&interview_ir("blank"), &mut blank_driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.compute[0].build_context, None);
    assert_eq!(value.compute[0].image, None);
    assert!(
        diagnostics
            .iter()
            .any(|item| item.message.contains("image build/push"))
    );
    assert!(blank_driver.exhausted());
}

#[test]
fn interview_validation_rejects_blank_build_context_and_duplicate_names() {
    let mut ir = interview_ir("demo");
    let mut api = compute_unit("api", ComputeKind::Web);
    api.source = Source::Interview;
    api.image = None;
    api.build_context = Some("   ".into());
    let mut sanitized = compute_unit("API", ComputeKind::Worker);
    sanitized.source = Source::Interview;
    sanitized.image = None;
    let mut uploads_compute = compute_unit("uploads", ComputeKind::Worker);
    uploads_compute.source = Source::Interview;
    uploads_compute.image = None;
    ir.compute.push(api);
    ir.compute.push(sanitized);
    ir.compute.push(uploads_compute);
    ir.datastores.push(crate::ir::Datastore {
        name: "api".into(),
        engine: DatastoreEngine::Postgres,
        version: None,
        detected: false,
    });
    ir.storage.push(crate::ir::StorageNode {
        name: "uploads".into(),
        kind: StorageKind::Uploads,
        source: Source::Interview,
        shared_by: Vec::new(),
        size_gb: None,
    });
    let issues = validate_interview_ir(&ir);
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("compute.0.buildContext")),
        "{issues:?}"
    );
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("collides") && issue.contains("\"api\"")),
        "{issues:?}"
    );
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("duplicate name") && issue.contains("\"api\"")),
        "{issues:?}"
    );
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("duplicate name") && issue.contains("\"uploads\"")),
        "{issues:?}"
    );
}

#[test]
fn compose_adaptive_service_names_deduplicates_and_handles_sanitized_collisions() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "us-east-1".into(),
        "containers".into(),
        "api, api, web_a, web-a".into(),
        "worker".into(),
        "fargate".into(),
        "fargate".into(),
        false.into(),
        false.into(),
    ]);
    let result = run_interview(&compose_ir("shop"), &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(
        value
            .compute
            .iter()
            .map(|unit| unit.name.as_str())
            .collect::<Vec<_>>(),
        vec!["api", "web_a"]
    );
    assert!(
        diagnostics
            .iter()
            .any(|item| { item.message.contains("duplicate service name \"api\"") })
    );
    assert!(diagnostics.iter().any(|item| {
        item.message.contains("\"web-a\"")
            && item.message.contains("\"web_a\"")
            && item.message.contains("sanitization")
    }));
    assert!(driver.exhausted());
}

#[test]
fn compose_adaptive_need_database_avoids_existing_compute_name_collision() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "postgres".into(),
        false.into(),
    ]);
    let mut ir = compose_ir("shop");
    let mut existing = compute_unit("postgres", ComputeKind::Worker);
    existing.target = Some(ComputeTarget::Fargate);
    ir.compute.push(existing);
    let result = run_interview(&ir, &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.datastores.len(), 1);
    assert_ne!(value.datastores[0].name, "postgres");
    assert_eq!(value.datastores[0].name, "postgres-2");
    assert!(diagnostics.iter().any(|item| {
        item.message.contains("datastore name \"postgres\"")
            && item.message.contains("already used")
    }));
    assert!(driver.exhausted());
}

#[test]
fn compose_adaptive_stateful_units_emit_deferred_warning() {
    let mut driver = scripted(vec![
        "balanced".into(),
        "us-east-1".into(),
        "vms".into(),
        "api".into(),
        false.into(),
        false.into(),
    ]);
    let result = run_interview(&compose_ir("legacy"), &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.compute[0].kind, ComputeKind::Stateful);
    assert!(diagnostics.iter().any(|item| {
        item.message
            .contains("stateful service \"api\" is deferred")
    }));
    assert!(driver.exhausted());
}

#[test]
fn clack_driver_maps_not_connected_to_non_cancelled_error() {
    let error = super::human::map_error(std::io::Error::from(std::io::ErrorKind::NotConnected));
    assert!(
        matches!(error, InterviewError::Failed(ref message) if message.contains("terminal")),
        "unexpected error: {error:?}"
    );
    let cancelled = super::human::map_error(std::io::Error::from(std::io::ErrorKind::Interrupted));
    assert!(matches!(cancelled, InterviewError::Cancelled(_)));
}

#[test]
fn compose_interview_marks_source_mixed_on_budget_change() {
    let mut driver = scripted(vec![
        "production".into(),
        "us-east-1".into(),
        false.into(),
        false.into(),
    ]);
    let mut ir = compose_ir("shop");
    let mut worker = compute_unit("worker", ComputeKind::Worker);
    worker.target = Some(ComputeTarget::Fargate);
    ir.compute.push(worker);
    let result = run_interview(&ir, &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, .. } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.meta.budget, Budget::Production);
    assert_eq!(value.meta.source, Source::Mixed);
    assert!(driver.exhausted());
}

#[test]
fn compose_interview_marks_source_mixed_on_provider_and_default_region_change() {
    let mut driver = scripted(vec!["us-central1".into(), false.into(), false.into()]);
    let mut ir = compose_ir("shop");
    ir.compute.push(compute_unit("worker", ComputeKind::Worker));
    let result = run_interview(
        &ir,
        &mut driver,
        Some(ProviderId::Gcp),
        Some(Budget::Balanced),
    )
    .unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert_eq!(value.meta.provider, ProviderId::Gcp);
    assert_eq!(value.meta.region, "us-central1");
    assert_eq!(value.meta.source, Source::Mixed);
    assert!(
        diagnostics
            .iter()
            .any(|item| item.message.contains("Cloud Run job"))
    );
    assert!(driver.exhausted());
}

#[test]
fn declining_keep_volumes_removes_persistent_volume_deferred_warning() {
    let mut driver = scripted(vec![
        "aws".into(),
        "balanced".into(),
        "us-east-1".into(),
        true.into(),
        "api".into(),
        "worker".into(),
        "unknown".into(),
        "fargate".into(),
        true.into(),
        "data".into(),
        false.into(),
        false.into(),
        "".into(),
        false.into(),
        false.into(),
        true.into(),
    ]);
    let result = run_interview(&interview_ir("volumes"), &mut driver, None, None).unwrap();
    let InterviewResult::Ok { value, diagnostics } = result else {
        panic!("expected successful interview");
    };
    assert!(value.storage.is_empty());
    assert!(
        diagnostics
            .iter()
            .any(|item| item.message.contains("volume \"data\" skipped"))
    );
    assert!(!diagnostics.iter().any(|item| {
        item.severity == crate::ir::DiagnosticSeverity::Warning
            && item.message.contains("persistent volume for")
    }));
    let final_review = driver
        .questions
        .iter()
        .find(|question| question.id == "final-review")
        .expect("final review prompt");
    assert!(!final_review.prompt.contains("persistent volume"));
    assert!(driver.exhausted());
}

#[test]
fn catalog_state_questions_report_current_ir_counts() {
    let meta = Meta::new("demo", Source::Compose);
    let workload = super::catalog::question_workload(&meta, 2, 3, 1);
    let names = super::catalog::question_service_names(&meta, 2, 3, 1);
    let kind = super::catalog::question_service_type(&meta, 2, 3, 1);
    for question in [workload, names, kind] {
        assert_eq!(question.state["services"], 2);
        assert_eq!(question.state["datastores"], 3);
        assert_eq!(question.state["storage"], 1);
    }
}

#[test]
fn provider_question_does_not_claim_azure_emits_key_vault() {
    let question =
        super::catalog::question_provider(&Meta::new("demo", Source::Interview), 0, 0, 0);
    let details = question.details.join(" ");
    assert!(details.contains("Key Vault references remain deferred"));
    assert!(!details.contains("Azure renders Container Apps, Flexible Server and Key Vault"));
    let azure = question
        .options
        .iter()
        .find(|option| option.value == "azure")
        .expect("azure option");
    let hint = azure.hint.as_deref().unwrap_or_default();
    assert!(!hint.contains("Key Vault"));
    assert!(hint.contains("Blob storage"));
}

#[test]
fn compatible_targets_follow_budget_order() {
    let cheapest = compatible_targets(
        Budget::Cheapest,
        ProviderId::Aws,
        ComputeKind::Web,
        true,
        Some("public.ecr.aws/example/web:1"),
    );
    assert_eq!(
        cheapest
            .iter()
            .map(|choice| choice.target)
            .collect::<Vec<_>>(),
        vec![
            ComputeTarget::Ec2,
            ComputeTarget::Apprunner,
            ComputeTarget::Fargate
        ]
    );
    let balanced = compatible_targets(
        Budget::Balanced,
        ProviderId::Aws,
        ComputeKind::Web,
        true,
        Some("public.ecr.aws/example/web:1"),
    );
    assert_eq!(
        balanced
            .iter()
            .map(|choice| choice.target)
            .collect::<Vec<_>>(),
        vec![
            ComputeTarget::Apprunner,
            ComputeTarget::Fargate,
            ComputeTarget::Ec2
        ]
    );
    let production = compatible_targets(
        Budget::Production,
        ProviderId::Aws,
        ComputeKind::Web,
        false,
        Some("nginx"),
    );
    assert_eq!(
        production
            .iter()
            .map(|choice| choice.target)
            .collect::<Vec<_>>(),
        vec![ComputeTarget::Fargate, ComputeTarget::Ec2]
    );
}
