use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use dodeploy::compose::normalize_source;
use dodeploy::deferred::{add_registry_outputs, collect};
use dodeploy::ir::{Diagnostic, DiagnosticStage, ProjectIR, ProviderId};
use indexmap::IndexMap;
use serde_json::{Value, json};

fn run(args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
        .args(args)
        .output()
        .unwrap();
    let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}; stdout={}; stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap(), value)
}

#[test]
fn datastore_customizations_are_reported_without_exposing_commands() {
    let normalized = normalize_source(
        r#"
services:
  db:
    image: postgres:17
    command: ["postgres", "-c", "secret=SyntheticCommandSecret"]
    entrypoint: ["/custom-entrypoint"]
    volumes:
      - data:/var/lib/postgresql/data
      - type: bind
        source: ./init.sql
        target: /docker-entrypoint-initdb.d/init.sql
    configs: [database_config]
  cache:
    image: redis:8
    volumes:
      - ./redis.conf:/usr/local/etc/redis/redis.conf:ro
  ignored:
    image: mysql:8
    profiles: [local]
    command: mysqld --custom
volumes:
  data:
"#,
    )
    .unwrap();
    let manual: Vec<_> = normalized
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_manual_requirement())
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(manual.len(), 5, "{manual:?}");
    assert!(manual.iter().any(|message| message.contains(": command ")));
    assert!(
        manual
            .iter()
            .any(|message| message.contains(": entrypoint "))
    );
    assert!(manual.iter().any(|message| message.contains("init.sql")));
    assert!(manual.iter().any(|message| message.contains("redis.conf")));
    assert!(manual.iter().any(|message| message.contains("configs")));
    assert!(
        manual
            .iter()
            .all(|message| !message.contains("SyntheticCommandSecret"))
    );
    assert!(manual.iter().all(|message| !message.contains("ignored")));
    assert!(
        manual
            .iter()
            .all(|message| !message.contains("data:/var/lib/postgresql/data"))
    );
}

#[test]
fn cli_deferred_checks_and_force_work_across_providers() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("compose.yaml");
    let out = temp.path().join("out");
    fs::write(
        &input,
        "services:\n  db:\n    image: postgres:16\n    command: postgres -c max_connections=50\n",
    )
    .unwrap();
    let input = input.to_str().unwrap();
    let out_str = out.to_str().unwrap();

    for provider in ["aws", "azure", "gcp"] {
        let args = [
            "generate",
            input,
            "--provider",
            provider,
            "--no-interview",
            "--out",
            out_str,
            "--json",
            "--fail-on-deferred",
            "--allow-provider-change",
        ];
        let (status, result) = run(&args);
        assert_eq!(status, 1, "{provider}: {result}");
        assert_eq!(result["status"], "deferred");
        assert!(
            result["deferred"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item.as_str().unwrap().contains("datastore \"db\": command"))
        );

        let edited = format!(
            "{}\n# user edit\n",
            fs::read_to_string(out.join("network.tf")).unwrap()
        );
        fs::write(out.join("network.tf"), &edited).unwrap();
        let (status, result) = run(&args);
        assert_eq!(status, 1);
        assert_eq!(result["status"], "error");
        assert_eq!(fs::read_to_string(out.join("network.tf")).unwrap(), edited);

        let mut preview = args.to_vec();
        preview.push("--preview");
        let (_, result) = run(&preview);
        assert!(result["preview"].is_object());
        assert_eq!(fs::read_to_string(out.join("network.tf")).unwrap(), edited);

        let mut forced = args.to_vec();
        forced.push("--force");
        let (_, result) = run(&forced);
        assert_eq!(result["status"], "deferred");
        assert_ne!(fs::read_to_string(out.join("network.tf")).unwrap(), edited);
    }
}

#[test]
fn strict_production_passes_for_a_simple_published_service() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("compose.yaml");
    fs::write(
        &input,
        "services:\n  worker:\n    image: ghcr.io/example/worker:1.0\n    labels:\n      dodeploy.execution: continuous\n",
    )
    .unwrap();
    for provider in ["aws", "azure", "gcp"] {
        let (status, result) = run(&[
            "generate",
            input.to_str().unwrap(),
            "--provider",
            provider,
            "--budget",
            "balanced",
            "--no-interview",
            "--preview",
            "--json",
            "--strict-production",
        ]);
        assert_eq!(status, 0, "{provider}: {result}");
        assert_eq!(result["deferred"], json!([]));
    }
}

#[test]
fn strict_production_blocks_unsupported_workloads_and_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let spec = temp.path().join("spec.json");
    fs::write(
        &spec,
        json!({
            "meta": {"name": "demo", "budget": "production"},
            "compute": [
                {"name": "stateful", "source": "compose", "kind": "stateful", "image": "ghcr.io/example/state:1"},
                {"name": "box", "source": "compose", "kind": "worker", "target": "ec2", "image": "ghcr.io/example/box:1", "env": {"API_TOKEN": "SyntheticSecret"}, "secrets": ["API_TOKEN", "INVALID SECRET"]}
            ],
            "storage": [{"name": "uploads", "kind": "shared-volume", "source": "compose", "sharedBy": ["stateful"]}]
        })
        .to_string(),
    )
    .unwrap();
    let (status, invalid) = run(&[
        "generate",
        "--spec",
        spec.to_str().unwrap(),
        "--provider",
        "aws",
        "--preview",
        "--json",
        "--strict-production",
    ]);
    assert_eq!(status, 1, "{invalid}");
    assert!(
        invalid["diagnostics"]
            .to_string()
            .contains("invalid environment variable name"),
        "{invalid}"
    );
    assert!(!invalid.to_string().contains("SyntheticSecret"));
    let mut valid: Value = serde_json::from_str(&fs::read_to_string(&spec).unwrap()).unwrap();
    valid["compute"][1]["secrets"] = json!(["API_TOKEN"]);
    fs::write(&spec, valid.to_string()).unwrap();

    for provider in ["aws", "azure", "gcp"] {
        if provider != "aws" {
            let mut value: Value =
                serde_json::from_str(&fs::read_to_string(&spec).unwrap()).unwrap();
            value["meta"]["provider"] = json!(provider);
            value["meta"]["region"] = json!(if provider == "gcp" {
                "us-central1"
            } else {
                "eastus"
            });
            value["compute"][1]
                .as_object_mut()
                .unwrap()
                .remove("target");
            fs::write(&spec, value.to_string()).unwrap();
        }
        let (status, result) = run(&[
            "generate",
            "--spec",
            spec.to_str().unwrap(),
            "--provider",
            provider,
            "--preview",
            "--json",
            "--strict-production",
        ]);
        assert_eq!(status, 1, "{provider}: {result}");
        let deferred = result["deferred"].to_string();
        assert!(deferred.contains("stateful"), "{provider}: {deferred}");
        assert!(deferred.contains("uploads"), "{provider}: {deferred}");
        assert!(!result.to_string().contains("SyntheticSecret"));
        if provider == "aws" {
            let preview = result["preview"].to_string();
            assert!(
                preview.contains("aws_secretsmanager_secret.secret_box_api_token.arn"),
                "{result}"
            );
            assert!(!deferred.contains("API_TOKEN"), "{deferred}");
        }
    }
}

#[test]
fn shared_checks_collect_provider_diagnostics_and_registry_outputs() {
    let ir: ProjectIR = serde_json::from_value(json!({"meta": {"name": "demo"}})).unwrap();
    let mut files = IndexMap::from([
        (
            "compute.tf".to_string(),
            "resource \"aws_ecr_repository\" \"api\" {\n  name = \"api\"\n}\n".to_string(),
        ),
        ("outputs.tf".to_string(), String::new()),
    ]);
    add_registry_outputs(&mut files);
    add_registry_outputs(&mut files);
    assert_eq!(
        files["outputs.tf"]
            .matches("output \"dodeploy_container_registries\"")
            .count(),
        1
    );
    assert!(files["outputs.tf"].contains("aws_ecr_repository.api.repository_url"));

    let diagnostics = vec![
        Diagnostic::manual_requirement(DiagnosticStage::Render, "configure\nthe service"),
        Diagnostic::warning(DiagnosticStage::Render, "provider warning"),
    ];
    let normal = collect(&ir, ProviderId::Aws, &files, &diagnostics, false);
    assert_eq!(
        normal,
        vec!["# TODO(dodeploy): configure\\nthe service".to_string()]
    );
    let strict = collect(&ir, ProviderId::Aws, &files, &diagnostics, true);
    assert!(strict.iter().any(|item| item.contains("provider warning")));
    assert!(
        strict
            .iter()
            .any(|item| item.contains("aws_ecr_repository.api"))
    );
}

#[test]
fn mcp_supports_strict_production_and_forced_writes() {
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("out");
    fs::create_dir(&out).unwrap();
    fs::write(out.join("compute.tf"), "existing").unwrap();

    let call = |id: u32, force: bool, strict: bool| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "dodeploy_generate",
                "arguments": {
                    "spec": {
                        "meta": {"name": "demo"},
                        "compute": [{"name": "api", "source": "compose", "kind": "worker", "buildContext": "."}]
                    },
                    "provider": "aws",
                    "out": out,
                    "force": force,
                    "strictProduction": strict
                }
            }
        })
        .to_string()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", call(1, false, false)).unwrap();
        writeln!(stdin, "{}", call(2, true, false)).unwrap();
        writeln!(stdin, "{}", call(3, false, true)).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let responses: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 3);
    assert_eq!(responses[0]["result"]["isError"], true);
    assert_ne!(responses[1]["result"]["isError"], true);
    assert_eq!(responses[2]["result"]["isError"], true);
    let strict: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(strict["status"], "deferred");
}

#[test]
fn strict_checks_report_file_secret_delivery_once_per_provider() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("compose.yaml");
    fs::write(
        &input,
        r#"
services:
  api:
    image: ghcr.io/example/api:1.0
    environment:
      API_TOKEN_FILE: /run/secrets/api_token
      OTHER_TOKEN_FILE: /run/secrets/../invalid
    secrets: [api_token]
secrets:
  api_token:
    external: true
"#,
    )
    .unwrap();

    for provider in ["aws", "azure", "gcp"] {
        let (status, result) = run(&[
            "generate",
            input.to_str().unwrap(),
            "--provider",
            provider,
            "--budget",
            "balanced",
            "--no-interview",
            "--preview",
            "--json",
            "--strict-production",
        ]);
        assert_eq!(status, 1, "{provider}: {result}");
        let deferred: Vec<&str> = result["deferred"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap())
            .collect();
        let api: Vec<_> = deferred
            .iter()
            .filter(|item| item.contains("\"API_TOKEN_FILE\""))
            .collect();
        let other: Vec<_> = deferred
            .iter()
            .filter(|item| {
                item.contains("\"OTHER_TOKEN_FILE\"") && !item.contains("undefined Compose secret")
            })
            .collect();
        assert_eq!(
            deferred
                .iter()
                .filter(|item| {
                    item.contains("\"OTHER_TOKEN_FILE\"")
                        && item.contains("undefined Compose secret")
                })
                .count(),
            1,
            "{provider}: {deferred:?}"
        );
        if provider == "gcp" {
            assert!(api.is_empty(), "{provider}: {deferred:?}");
            assert!(
                result["preview"]["compute.tf"]
                    .as_str()
                    .unwrap()
                    .contains("mount_path")
            );
        } else {
            assert_eq!(api.len(), 1, "{provider}: {deferred:?}");
        }
        assert_eq!(other.len(), 1, "{provider}: {deferred:?}");
        let unique: std::collections::BTreeSet<_> = deferred.iter().collect();
        assert_eq!(unique.len(), deferred.len(), "{provider}: {deferred:?}");
    }
}

#[test]
fn relocated_gcp_secret_files_report_only_the_changed_paths() {
    let (status, result) = run(&[
        "generate",
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tests/compose/fixtures/minishop.yaml"
        ),
        "--provider",
        "gcp",
        "--budget",
        "production",
        "--no-interview",
        "--preview",
        "--json",
        "--strict-production",
    ]);
    assert_eq!(status, 1, "{result}");
    let deferred = result["deferred"].to_string();
    assert!(!deferred.contains("confirm how secret"), "{deferred}");
    assert!(
        deferred.contains("Cloud Run cannot mount multiple secrets in one directory"),
        "{deferred}"
    );
    assert!(
        deferred.contains("configure the partial Terraform backend"),
        "{deferred}"
    );
}

#[test]
fn connection_resolution_preserves_external_and_ambiguous_targets() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("compose.yaml");
    for (connection, synthesized) in [
        ("postgres://shop:SyntheticSecret@second:5432/shop", true),
        (
            "postgres://shop:SyntheticSecret@external.example.com:5432/shop",
            false,
        ),
        (
            "postgres://shop:SyntheticSecret@second:5432/shop,extra",
            false,
        ),
        (
            "postgres://shop:SyntheticSecret@second:5432/shop?host=external.example.com",
            false,
        ),
    ] {
        fs::write(
            &input,
            format!(
                r#"
services:
  api:
    image: ghcr.io/example/api:1.0
    environment:
      DATABASE_DSN: "{connection}"
    depends_on: [first, second]
  first:
    image: mysql:8.0
  second:
    image: postgres:16
    environment:
      POSTGRES_USER: shop
      POSTGRES_DB: shop
"#
            ),
        )
        .unwrap();
        for provider in ["aws", "azure", "gcp"] {
            let (_, result) = run(&[
                "generate",
                input.to_str().unwrap(),
                "--provider",
                provider,
                "--budget",
                "balanced",
                "--no-interview",
                "--preview",
                "--json",
            ]);
            let files = result["preview"]
                .as_object()
                .unwrap_or_else(|| panic!("{provider}: {result}"));
            let output = files
                .values()
                .map(|value| value.as_str().unwrap())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(!output.contains("SyntheticSecret"), "{provider}: {result}");
            let target = match provider {
                "aws" => "aws_db_instance.second.address",
                "azure" => "azurerm_postgresql_flexible_server.second.fqdn",
                _ => "google_sql_database_instance.second.private_ip_address",
            };
            let connection_found = output
                .lines()
                .any(|line| line.contains("postgres://") && line.contains(target));
            assert_eq!(
                connection_found, synthesized,
                "{provider}: {connection}: {result}"
            );
            if !synthesized {
                assert!(
                    result["deferred"].to_string().contains("DATABASE_DSN"),
                    "{provider}: {connection}: {result}"
                );
            }
        }
    }
}

#[test]
fn conflicting_secret_definitions_are_reported_on_aws_and_azure() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("compose.yaml");
    fs::write(
        &input,
        r#"
services:
  api:
    image: ghcr.io/example/api:1.0
    environment:
      API_TOKEN_FILE: /run/secrets/api_token
      API_TOKEN: SyntheticSecret
"#,
    )
    .unwrap();
    for provider in ["aws", "azure"] {
        let (status, result) = run(&[
            "generate",
            input.to_str().unwrap(),
            "--provider",
            provider,
            "--no-interview",
            "--preview",
            "--json",
            "--fail-on-deferred",
        ]);
        assert_eq!(status, 1, "{provider}: {result}");
        assert!(
            result["diagnostics"]
                .to_string()
                .contains("both define environment variable"),
            "{provider}: {result}"
        );
        assert!(!result.to_string().contains("SyntheticSecret"));
    }
}
