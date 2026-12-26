use dodeploy::compose::normalize_source;
use dodeploy::ir::{DiagnosticSeverity, ProjectIR, ProviderId, RenderResult};
use serde_json::{Value, json};

const PROVIDERS: [ProviderId; 3] = [ProviderId::Aws, ProviderId::Gcp, ProviderId::Azure];

fn compose(source: &str) -> ProjectIR {
    normalize_source(source).unwrap().ir
}

fn spec(compute: Value) -> ProjectIR {
    serde_json::from_value(json!({"meta": {"name": "shop"}, "compute": compute})).unwrap()
}

fn render(ir: &ProjectIR, provider: ProviderId) -> RenderResult {
    let mut ir = ir.clone();
    ir.meta.provider = provider;
    ir.meta.region = match provider {
        ProviderId::Aws => "us-east-1",
        ProviderId::Gcp => "us-central1",
        ProviderId::Azure => "eastus",
    }
    .to_string();
    let result = dodeploy::providers::render(provider, &ir);
    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error),
        "{provider:?}: {:?}",
        result.diagnostics
    );
    result
}

fn deferred(ir: &ProjectIR, provider: ProviderId, result: &RenderResult, strict: bool) -> String {
    dodeploy::deferred::collect(ir, provider, &result.files, &result.diagnostics, strict).join("\n")
}

fn all(result: &RenderResult) -> String {
    result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

fn block<'a>(text: &'a str, kind: &str, name: &str) -> &'a str {
    let start = text
        .find(&format!("resource \"{kind}\" \"{name}\" {{"))
        .unwrap_or_else(|| panic!("missing {kind}.{name}:\n{text}"));
    let rest = &text[start..];
    let end = rest.find("\n}").map(|i| i + 2).unwrap_or(rest.len());
    &rest[..end]
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn gcp_workers_report_finite_execution_and_support_continuous_mode() {
    let ir = compose(
        r#"
services:
  default-worker:
    image: ghcr.io/example/worker:1
  continuous:
    image: ghcr.io/example/worker:1
    labels:
      dodeploy.execution: continuous
    environment:
      MODE: continuous
      API_TOKEN: SyntheticWorkerSecret
      DB_PASSWORD_FILE: /run/secrets/db_password
  finite:
    image: ghcr.io/example/worker:1
    labels:
      dodeploy.role: worker
      dodeploy.execution: one-shot
"#,
    );
    let gcp = render(&ir, ProviderId::Gcp);
    let compute = &gcp.files["compute.tf"];
    block(compute, "google_cloud_run_v2_job", "default-worker");
    block(compute, "google_cloud_run_v2_job", "finite");
    let continuous = block(compute, "google_cloud_run_v2_worker_pool", "continuous");
    assert!(compact(continuous).contains("manual_instance_count=1"));
    assert!(continuous.contains("secret_key_ref"));
    assert!(continuous.contains("mount_path = \"/run/secrets\""));
    assert!(!continuous.contains("ingress"));
    assert!(!continuous.contains("max_retries"));
    assert!(gcp.files["providers.tf"].contains(">= 6.37.0, < 7.0.0"));

    let items = deferred(&ir, ProviderId::Gcp, &gcp, false);
    assert!(items.contains("service \"default-worker\": Cloud Run job runs a finite task"));
    assert!(!items.contains("service \"continuous\": Cloud Run job"));
    assert!(!items.contains("service \"finite\": Cloud Run job"));
    assert!(!all(&gcp).contains("SyntheticWorkerSecret"));

    let serialized = serde_json::to_value(&ir).unwrap();
    assert_eq!(serialized["compute"][1]["execution"], "continuous");
    assert_eq!(serialized["compute"][2]["execution"], "one-shot");
    assert!(serialized["compute"][0].get("execution").is_none());

    let mut production = ir.clone();
    production.meta.budget = dodeploy::ir::Budget::Production;
    let result = render(&production, ProviderId::Gcp);
    assert!(
        compact(block(
            &result.files["compute.tf"],
            "google_cloud_run_v2_worker_pool",
            "continuous"
        ))
        .contains("manual_instance_count=2")
    );

    for provider in [ProviderId::Aws, ProviderId::Azure] {
        let result = render(&ir, provider);
        let items = deferred(&ir, provider, &result, false);
        assert!(!items.contains("Cloud Run job"));
        assert!(items.contains("service \"finite\": one-shot execution was requested"));
        assert!(!all(&result).contains("SyntheticWorkerSecret"));
        if provider == ProviderId::Aws {
            block(&result.files["compute.tf"], "aws_ecs_service", "continuous");
        } else {
            block(
                &result.files["compute.tf"],
                "azurerm_container_app",
                "continuous",
            );
        }
    }
}

#[test]
fn invalid_worker_execution_labels_are_reported() {
    let normalized = normalize_source(
        r#"
services:
  worker:
    image: ghcr.io/example/worker:1
    labels:
      dodeploy.execution: sometimes
  web:
    image: nginx:1.27
    labels:
      dodeploy.role: web
      dodeploy.execution: continuous
"#,
    )
    .unwrap();
    assert!(
        normalized
            .diagnostics
            .iter()
            .any(|d| d.message.contains("must be \"continuous\" or \"one-shot\""))
    );
    assert!(
        normalized
            .diagnostics
            .iter()
            .any(|d| d.message.contains("applies only to workers"))
    );
    assert!(normalized.ir.compute.iter().all(|u| u.execution.is_none()));
}

#[test]
fn mongodb_uses_managed_aws_or_explains_external_setup() {
    let ir = compose(
        r#"
services:
  web:
    image: nginx:1.27
    ports: ["8080:80"]
    environment:
      MONGO_URL: mongodb://user:SyntheticMongoSecret@reviews:27017/reviews
  reviews:
    image: mongo:7
"#,
    );
    for provider in PROVIDERS {
        let result = render(&ir, provider);
        let items = deferred(&ir, provider, &result, false);
        assert!(!all(&result).contains("SyntheticMongoSecret"));
        assert!(!items.contains("SyntheticMongoSecret"));
        match provider {
            ProviderId::Aws => {
                assert!(result.files["data.tf"].contains("aws_docdb_cluster"));
                assert!(!items.contains("MongoDB is not provisioned"));
            }
            ProviderId::Gcp | ProviderId::Azure => {
                assert!(items.contains("datastore \"reviews\": MongoDB is not provisioned"));
                assert!(items.contains("sensitive Terraform variable"));
                assert!(!items.contains("section \"datastore-reviews\" failed"));
                assert!(result.files["variables.tf"].contains("sensitive"));
                assert!(result.files["compute.tf"].contains("MONGO_URL"));
                if provider == ProviderId::Gcp {
                    assert!(items.contains("MongoDB Atlas"));
                } else {
                    assert!(items.contains("Cosmos DB"));
                }
            }
        }
    }
}

#[test]
fn stateful_services_brokers_and_search_engines_report_persistence_requirements() {
    let mut ir = compose(
        r#"
services:
  broker:
    image: rabbitmq:3
    expose: ["5672"]
  search:
    image: opensearchproject/opensearch@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
    expose: ["9200"]
  events:
    image: localhost:5000/bitnami/kafka:3
  web:
    image: ghcr.io/example/rabbitmq-dashboard:1
    ports: ["8080:80"]
  dashboard:
    image: opensearchproject/opensearch-dashboards:2
    ports: ["5601:5601"]
"#,
    );
    let stateful = spec(json!([{
        "name": "storage", "source": "compose", "kind": "stateful",
        "image": "ghcr.io/example/storage:1"
    }]));
    ir.compute.extend(stateful.compute);

    for provider in PROVIDERS {
        let result = render(&ir, provider);
        let items = deferred(&ir, provider, &result, false);
        for (service, product) in [
            ("broker", "RabbitMQ"),
            ("search", "OpenSearch"),
            ("events", "Kafka"),
        ] {
            let line = items
                .lines()
                .find(|line| line.contains(&format!("service \"{service}\": {product}")))
                .unwrap_or_else(|| panic!("{provider:?}: {items}"));
            assert!(line.contains("without persistent storage"));
        }
        assert!(items.contains("stateful service \"storage\": no deployment was generated"));
        assert!(items.contains("configure backups"));
        assert!(!items.contains("service \"web\":"));
        assert!(!items.contains("service \"dashboard\":"));
        // Existing container deployments remain generated.
        assert!(all(&result).contains("rabbitmq:3"));
    }
}

fn aws_runtime_project() -> ProjectIR {
    let unit = |name: &str, target: &str| {
        json!({
            "name": name,
            "source": "compose",
            "kind": "web",
            "target": target,
            "image": "public.ecr.aws/nginx/nginx:1.27",
            "ports": [{"container": 8080, "host": 8080, "public": true}],
            "env": {
                "API_TOKEN": "SyntheticRuntimeSecret",
                "DB_PASSWORD_FILE": "/run/secrets/db_password",
                "DATABASE_DSN": "postgres://dodeploy:SyntheticRuntimeSecret@db:5432/postgres"
            },
            "secrets": ["API_TOKEN", "DB_PASSWORD_FILE", "DATABASE_DSN"]
        })
    };
    serde_json::from_value(json!({
        "meta": {"name": "shop", "provider": "aws"},
        "compute": [unit("box", "ec2"), unit("runner", "apprunner"), unit("api", "fargate")],
        "datastores": [{"name": "db", "engine": "postgres", "version": "16", "detected": true}]
    }))
    .unwrap()
}

#[test]
fn ec2_and_app_runner_inject_scoped_secrets() {
    let ir = aws_runtime_project();
    let result = render(&ir, ProviderId::Aws);
    let output = all(&result);
    assert!(!output.contains("SyntheticRuntimeSecret"));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| !d.message.contains("SyntheticRuntimeSecret"))
    );

    let ec2 = &result.files["ec2.tf"];
    assert!(ec2.contains("secretsmanager get-secret-value"));
    assert!(ec2.contains("-e 'API_TOKEN'"));
    assert!(ec2.contains("-e 'DB_PASSWORD_FILE=/run/secrets/db_password'"));
    assert!(ec2.contains(":/run/secrets/db_password:ro'"));
    assert!(ec2.contains("aws_iam_instance_profile.ec2_secrets.name"));
    assert!(ec2.contains("aws_secretsmanager_secret_version.secret_box_api_token"));
    let ec2_policy = block(ec2, "aws_iam_role_policy", "ec2_secrets");
    assert!(ec2_policy.contains("secret_box_api_token"));
    assert!(!ec2_policy.contains("secret_runner_"));
    assert!(!ec2_policy.contains("secret_api_"));

    let runner = &result.files["apprunner.tf"];
    let service = block(runner, "aws_apprunner_service", "runner");
    assert!(service.contains("runtime_environment_secrets"));
    assert!(
        service.contains("\"API_TOKEN\" = aws_secretsmanager_secret.secret_runner_api_token.arn")
    );
    assert!(
        service
            .contains("\"DB_PASSWORD\" = aws_secretsmanager_secret.secret_runner_db_password.arn")
    );
    assert!(service.contains("instance_role_arn"));
    assert!(service.contains("aws_secretsmanager_secret_version.secret_runner_api_token"));
    let runner_policy = block(runner, "aws_iam_role_policy", "apprunner_secrets_runner");
    assert!(runner_policy.contains("secret_runner_api_token"));
    assert!(!runner_policy.contains("secret_box_"));
    assert!(runner.contains("tasks.apprunner.amazonaws.com"));

    let ecs_policy = block(
        &result.files["compute.tf"],
        "aws_iam_role_policy",
        "ecs_secrets",
    );
    assert!(ecs_policy.contains("secret_api_api_token"));
    assert!(!ecs_policy.contains("secret_box_"));
    assert!(!ecs_policy.contains("secret_runner_"));

    let items = deferred(&ir, ProviderId::Aws, &result, true);
    assert!(!items.contains("requires manual injection"));
    assert!(!items.contains("\"box\": file secret"));
    assert!(items.contains("\"runner\": file secret \"DB_PASSWORD_FILE\""));
    assert!(items.contains("\"api\": file secret \"DB_PASSWORD_FILE\""));

    // Database-only EC2 and App Runner projects must also create the
    // restricted application credentials referenced by their secrets.
    for index in [0, 1] {
        let mut single = ir.clone();
        single.compute = vec![ir.compute[index].clone()];
        let result = render(&single, ProviderId::Aws);
        assert!(
            result.files["data.tf"].contains("resource \"random_password\" \"app_db\""),
            "{}",
            all(&result)
        );
    }
}

#[test]
fn ec2_secrets_reuse_registry_role_and_preserve_fargate_inputs() {
    let mut ir = aws_runtime_project();
    ir.compute[0].image = Some("localhost:5000/shop/box:1".to_string());
    let result = render(&ir, ProviderId::Aws);
    let ec2 = &result.files["ec2.tf"];
    assert!(compact(ec2).contains("iam_instance_profile=aws_iam_instance_profile.ec2_ecr.name"));
    assert!(
        compact(block(ec2, "aws_iam_role_policy", "ec2_secrets"))
            .contains("role=aws_iam_role.ec2_ecr.name")
    );
    assert!(!ec2.contains("resource \"aws_iam_role\" \"ec2_secrets\""));

    // Different service/key combinations can sanitize to the same input name.
    let fargate = json!({
        "name": "a-b", "source": "compose", "kind": "worker",
        "image": "nginx:1", "secrets": ["C_TOKEN"]
    });
    let ec2 = json!({
        "name": "a", "source": "compose", "kind": "worker", "target": "ec2",
        "image": "nginx:1", "secrets": ["b_C_TOKEN"]
    });
    let second = json!({
        "name": "a_b_C", "source": "compose", "kind": "worker",
        "image": "nginx:1", "secrets": ["TOKEN"]
    });
    let baseline = render(
        &spec(json!([fargate.clone(), second.clone()])),
        ProviderId::Aws,
    );
    let mixed = render(&spec(json!([ec2, fargate, second])), ProviderId::Aws);
    for line in baseline.files["variables.tf"]
        .lines()
        .filter(|line| line.starts_with("variable "))
    {
        assert!(mixed.files["variables.tf"].contains(line), "{line}");
    }
    assert!(
        mixed.files["compute.tf"]
            .contains("resource \"aws_secretsmanager_secret\" \"secret_a_b_c_token\"")
    );
}

#[test]
fn file_secrets_preserve_supported_paths_on_each_provider() {
    let mut ir = compose(
        r#"
services:
  web:
    image: nginx:1.27
    ports: ["8080:80"]
    command: ["app", "--config", "/run/secrets/second"]
    environment:
      FIRST_TOKEN_FILE: /run/secrets/first
      SECOND_TOKEN_FILE: /run/secrets/second
      THIRD_TOKEN_FILE: /run/secrets/nested/third
"#,
    );
    let gcp = render(&ir, ProviderId::Gcp);
    let compute = &gcp.files["compute.tf"];
    assert!(
        compute.contains("value = \"/run/secrets/second\"")
            || compact(compute).contains("value=\"/run/secrets/second\"")
    );
    assert!(compact(compute).contains("mount_path=\"/run/secrets\""));
    assert_eq!(
        compute
            .matches("mount_path = \"/run/dodeploy-secrets/")
            .count(),
        2
    );
    let items = deferred(&ir, ProviderId::Gcp, &gcp, false);
    assert!(!items.contains("secret \"/run/secrets/second\" is mounted"));
    assert!(items.contains("secret \"/run/secrets/first\" is mounted"));

    let azure = render(&ir, ProviderId::Azure);
    let items = deferred(&ir, ProviderId::Azure, &azure, false);
    assert!(items.contains("AzureRM 4 provider does not support"));
    assert!(azure.files["compute.tf"].contains("FIRST_TOKEN"));

    ir.compute[0].target = Some(dodeploy::ir::ComputeTarget::Ec2);
    let aws = render(&ir, ProviderId::Aws);
    for path in [
        "/run/secrets/first",
        "/run/secrets/second",
        "/run/secrets/nested/third",
    ] {
        assert!(aws.files["ec2.tf"].contains(&format!(":{path}:ro'")));
    }
    assert!(!deferred(&ir, ProviderId::Aws, &aws, true).contains("file secret"));

    ir.compute[0]
        .env
        .insert("FIRST_TOKEN_FILE".into(), "/run/secrets/../escape".into());
    ir.compute[0]
        .env
        .insert("THIRD_TOKEN_FILE".into(), "/run/secrets/second".into());
    let aws = render(&ir, ProviderId::Aws);
    assert!(!aws.files["ec2.tf"].contains("../escape"));
    assert!(!aws.files["ec2.tf"].contains("-v '/var/lib/dodeploy-secrets/"));
    let items = deferred(&ir, ProviderId::Aws, &aws, false);
    for key in ["FIRST_TOKEN_FILE", "SECOND_TOKEN_FILE", "THIRD_TOKEN_FILE"] {
        assert!(items.contains(&format!("file secret \"{key}\" is translated")));
    }
}

#[cfg(unix)]
#[test]
fn ec2_startup_retrieves_secrets_without_exposing_them() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let mut ir = aws_runtime_project();
    ir.compute.truncate(1);
    ir.compute[0]
        .env
        .insert("PLAIN.NAME".into(), "SyntheticRuntimeSecret".into());
    ir.compute[0].secrets.push("PLAIN.NAME".into());
    let result = render(&ir, ProviderId::Aws);
    let ec2 = &result.files["ec2.tf"];
    let script = ec2
        .split_once("<<-EOF\n")
        .unwrap()
        .1
        .split_once("\nEOF")
        .unwrap()
        .0;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let write = |name: &str, content: &str| {
        let path = bin.join(name);
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    write("dnf", "#!/bin/bash\nexit 0\n");
    write("systemctl", "#!/bin/bash\nexit 0\n");
    write("sleep", "#!/bin/bash\nexit 0\n");
    write(
        "aws",
        r#"#!/usr/bin/env python3
import json, os, sys
if os.environ.get("FAIL_SECRETS") == "1":
    sys.exit(1)
print(json.dumps({"SecretString": "line one\n'$(echo unsafe)'\n"}))
"#,
    );
    write(
        "docker",
        r#"#!/usr/bin/env python3
import json, os, sys
with open(os.environ["TEST_ROOT"] + "/docker.json", "w") as out:
    json.dump({"args": sys.argv[1:], "token": os.environ.get("API_TOKEN"), "plain": os.environ.get("PLAIN.NAME")}, out)
"#,
    );

    let mut script = script.replace(
        "/var/lib/dodeploy-secrets",
        &root.join("persistent").to_string_lossy(),
    );
    while let Some(start) = script.find("${") {
        let end = start + script[start..].find('}').unwrap();
        script.replace_range(start..end + 1, "test-reference");
    }
    let path = root.join("start.sh");
    fs::write(&path, script).unwrap();
    let run = |fail: bool| {
        Command::new("bash")
            .arg(&path)
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .env("TEST_ROOT", root)
            .env("FAIL_SECRETS", if fail { "1" } else { "0" })
            .output()
            .unwrap()
    };
    let output = run(false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let recorded: Value =
        serde_json::from_str(&fs::read_to_string(root.join("docker.json")).unwrap()).unwrap();
    let expected = "line one\n'$(echo unsafe)'\n";
    assert_eq!(recorded["token"], expected);
    assert_eq!(recorded["plain"], expected);
    assert!(!recorded["args"].to_string().contains("line one"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("line one"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("line one"));
    let mounted = root.join("persistent/box/secret_box_db_password");
    assert_eq!(fs::read_to_string(mounted).unwrap(), expected);
    assert_eq!(
        fs::metadata(root.join("persistent"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    fs::remove_file(root.join("docker.json")).unwrap();
    let output = run(true);
    assert!(!output.status.success());
    assert!(!root.join("docker.json").exists());
}
