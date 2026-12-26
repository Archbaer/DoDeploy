use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const PROVIDERS: [&str; 3] = ["aws", "gcp", "azure"];

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn write(&self, name: &str, content: &str) -> String {
        let path = self.dir.path().join(name);
        fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_string()
    }

    fn generate(&self, provider: &str, input: &Value, spec: bool, preview: bool) -> (i32, Value) {
        let path = self.write(
            if spec { "spec.json" } else { "compose.yaml" },
            &serde_json::to_string(input).unwrap(),
        );
        let out = self.dir.path().join(format!("out-{provider}"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_dodeploy"));
        command.arg("generate");
        if spec {
            command.args(["--spec", &path]);
        } else {
            command.arg(&path);
        }
        command.args([
            "--provider",
            provider,
            "--no-interview",
            "--json",
            "--out",
            out.to_str().unwrap(),
        ]);
        if preview {
            command.arg("--preview");
        }
        let output = command.output().unwrap();
        let result = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!(
                "invalid output: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), result)
    }

    fn mcp(&self, name: &str, arguments: Value) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        });
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let output = child.wait_with_output().unwrap();
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("unexpected MCP response: {response}"));
        serde_json::from_str(text).unwrap()
    }
}

fn compose(service: Value) -> Value {
    json!({"name": "demo", "services": {"api": service}})
}

fn spec(unit: Value) -> Value {
    let mut base = json!({
        "name": "api", "source": "compose", "kind": "web",
        "image": "ghcr.io/example/api:1"
    });
    for (key, value) in unit.as_object().unwrap() {
        base[key] = value.clone();
    }
    json!({"meta": {"name": "demo"}, "compute": [base]})
}

fn files(result: &Value) -> String {
    result["preview"]
        .as_object()
        .unwrap_or_else(|| panic!("expected preview: {result}"))
        .values()
        .map(|value| value.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_private(result: &Value) {
    let text = result.to_string();
    assert!(
        !text.contains("SyntheticCredential"),
        "credential leaked: {text}"
    );
}

#[test]
fn credentials_are_protected_across_providers_and_interfaces() {
    let fixture = Fixture::new();
    let env = json!({
        "IPV6_ENDPOINT": "postgres://orders:SyntheticCredential@[2001:db8::1]:5432/orders",
        "DB_CONFIG": "host=db user=orders password=SyntheticCredential",
        "JDBC_CONFIG": "jdbc:postgresql://db:5432/orders?user=orders&password=SyntheticCredential",
        "SPECIAL_ENDPOINT": "postgres://orders:SyntheticCredential,comma@db:5432/orders",
        "SLASH_ENDPOINT": "postgres://orders:SyntheticCredential/slash@db:5432/orders",
        "APP_CONFIG": "{\"nested\":{\"password\":\"SyntheticCredential\"}}",
        "YAML_CONFIG": "database:\n  password: SyntheticCredential",
        "API_TOKEN": "SyntheticCredential",
        "LOG_LEVEL": "info"
    });
    for provider in PROVIDERS {
        let c = compose(json!({"image": "ghcr.io/example/api:1", "environment": env}));
        let s = spec(json!({"env": env}));
        for (input, is_spec) in [(&c, false), (&s, true)] {
            let (code, result) = fixture.generate(provider, input, is_spec, true);
            assert_eq!(code, 0, "{provider}: {result}");
            assert_private(&result);
            let rendered = files(&result);
            assert!(rendered.contains("LOG_LEVEL"), "{provider}: {rendered}");
            assert!(rendered.contains("APP_CONFIG"), "{provider}: {rendered}");

            let (code, written) = fixture.generate(provider, input, is_spec, false);
            assert_eq!(code, 0, "{provider}: {written}");
            for entry in fs::read_dir(fixture.dir.path().join(format!("out-{provider}"))).unwrap() {
                let content = fs::read_to_string(entry.unwrap().path()).unwrap();
                assert!(!content.contains("SyntheticCredential"));
            }
        }
        let result = fixture.mcp(
            "dodeploy_generate",
            json!({"spec": s, "provider": provider, "preview": true}),
        );
        assert_ne!(result["status"], "error", "{result}");
        assert_private(&result);
    }
}

#[test]
fn command_credentials_fail_without_exposing_values() {
    let fixture = Fixture::new();
    let cases = [
        (
            "command",
            json!(["server", "--password", "SyntheticCredential"]),
        ),
        (
            "command",
            json!(["server", "--password=SyntheticCredential"]),
        ),
        (
            "entrypoint",
            json!(["server", "--token=SyntheticCredential"]),
        ),
        (
            "healthcheck",
            json!({"test": ["CMD", "curl", "-H", "Authorization: Bearer SyntheticCredential"]}),
        ),
    ];
    for provider in PROVIDERS {
        for (field, value) in &cases {
            let mut service = json!({"image": "ghcr.io/example/api:1"});
            service[*field] = value.clone();
            let (code, result) = fixture.generate(provider, &compose(service), false, false);
            assert_eq!(code, 1, "{provider} {field}: {result}");
            assert_private(&result);
            assert!(result.to_string().contains(field), "{result}");

            let mut unit = json!({});
            if *field == "healthcheck" {
                unit["healthcheck"] = json!({
                    "command": value["test"], "intervalSeconds": 30,
                    "timeoutSeconds": 5, "retries": 3
                });
            } else {
                unit[*field] = value.clone();
            }
            let s = spec(unit);
            let (code, result) = fixture.generate(provider, &s, true, false);
            assert_eq!(code, 1, "{provider} spec {field}: {result}");
            assert_private(&result);
            let result = fixture.mcp(
                "dodeploy_generate",
                json!({"spec": s, "provider": provider, "preview": true}),
            );
            assert_eq!(result["status"], "error", "{result}");
            assert_private(&result);
            assert!(!fixture.dir.path().join(format!("out-{provider}")).exists());
        }
    }
}

#[test]
fn compose_secrets_and_environment_files_are_delivered() {
    let fixture = Fixture::new();
    fixture.write(
        "common.env",
        "# shared settings\nLOG_LEVEL=debug\nMODE=first\nSHARED=file\n",
    );
    fixture.write(
        "second.env",
        "export MODE='second'\nCUSTOM_CONFIG='{\"password\":\"SyntheticCredential\"}'\n",
    );
    fixture.write("secret.txt", "SyntheticCredential");
    let input = json!({
        "name": "demo",
        "services": {
            "payments": {
                "image": "ghcr.io/example/payments:1",
                "secrets": ["stripe"]
            },
            "custom": {
                "image": "ghcr.io/example/custom:1",
                "secrets": [{"source": "stripe", "target": "/etc/payment/key"}]
            },
            "mapped": {
                "image": "ghcr.io/example/mapped:1",
                "environment": {"STRIPE_FILE": "/run/secrets/stripe"},
                "secrets": ["stripe"]
            },
            "settings": {
                "image": "ghcr.io/example/settings:1",
                "env_file": [
                    "./common.env",
                    {"path": "./second.env"},
                    {"path": "./absent.env", "required": false}
                ],
                "environment": {"SHARED": "explicit"}
            }
        },
        "secrets": {"stripe": {"file": "./secret.txt"}}
    });
    for provider in PROVIDERS {
        let (code, result) = fixture.generate(provider, &input, false, true);
        assert_eq!(code, 0, "{provider}: {result}");
        assert_private(&result);
        let rendered = files(&result);
        for expected in ["LOG_LEVEL", "second", "explicit", "CUSTOM_CONFIG"] {
            assert!(
                rendered.contains(expected),
                "{provider}: missing {expected}\n{rendered}"
            );
        }
        assert!(rendered.contains("debug"), "{provider}: {rendered}");
        assert!(!rendered.contains("\"first\""), "{provider}: {rendered}");
        match provider {
            "gcp" => {
                assert!(rendered.contains("/run/secrets"), "{rendered}");
                assert!(rendered.contains("/etc/payment"), "{rendered}");
                assert!(!result["deferred"].to_string().contains("Compose secret"));
            }
            "azure" => {
                assert!(rendered.contains("storage_type = \"Secret\""), "{rendered}");
                assert!(rendered.contains("/run/secrets"), "{rendered}");
                assert!(rendered.contains("/etc/payment"), "{rendered}");
            }
            "aws" => {
                let deferred = result["deferred"].to_string();
                assert!(deferred.contains("payments"), "{result}");
                assert!(deferred.contains("STRIPE"), "{result}");
                assert!(rendered.contains("aws_secretsmanager_secret"), "{rendered}");
            }
            _ => unreachable!(),
        }
    }

    let path = fixture.dir.path().join("compose.yaml");
    let normalized =
        dodeploy::compose::normalize_source_at(&path, &fs::read_to_string(&path).unwrap()).unwrap();
    let mapped = normalized
        .ir
        .compute
        .iter()
        .find(|unit| unit.name == "mapped")
        .unwrap();
    assert!(mapped.secret_mounts.is_empty());
    assert!(mapped.secrets.contains(&"STRIPE_FILE".to_string()));
    let payments = normalized
        .ir
        .compute
        .iter()
        .find(|unit| unit.name == "payments")
        .unwrap();
    assert_eq!(payments.secret_mounts[0].target, "/run/secrets/stripe");
}

#[test]
fn unavailable_environment_files_and_undefined_secrets_are_reported() {
    let fixture = Fixture::new();
    for provider in PROVIDERS {
        let missing = compose(json!({
            "image": "ghcr.io/example/api:1",
            "env_file": "./missing.env"
        }));
        let (code, result) = fixture.generate(provider, &missing, false, true);
        assert_eq!(code, 0, "{result}");
        assert!(
            result["deferred"].to_string().contains("missing.env"),
            "{provider}: {result}"
        );

        let undefined = compose(json!({
            "image": "ghcr.io/example/api:1",
            "secrets": ["missing"]
        }));
        let (code, result) = fixture.generate(provider, &undefined, false, false);
        assert_eq!(code, 1, "{provider}: {result}");
        assert!(result.to_string().contains("not declared"), "{result}");

        let undefined_file = compose(json!({
            "image": "ghcr.io/example/api:1",
            "environment": {"SESSION_SECRET_FILE": "/run/secrets/missing"}
        }));
        let (_, result) = fixture.generate(provider, &undefined_file, false, true);
        assert!(
            result["deferred"]
                .to_string()
                .contains("undefined Compose secret"),
            "{provider}: {result}"
        );

        fixture.write("bad.env", "SyntheticCredential invalid line\n");
        let bad = compose(json!({
            "image": "ghcr.io/example/api:1",
            "env_file": "./bad.env"
        }));
        let (code, result) = fixture.generate(provider, &bad, false, false);
        assert_eq!(code, 1, "{provider}: {result}");
        assert_private(&result);
        assert!(result.to_string().contains("line 1"), "{result}");
    }
}

#[test]
fn unknown_spec_fields_are_rejected_with_paths_and_suggestions() {
    let fixture = Fixture::new();
    for provider in PROVIDERS {
        let mut s = spec(json!({
            "env": {"CUSTOM_VALUE": "SyntheticCredential"},
            "secret": ["CUSTOM_VALUE"]
        }));
        s["meta"]["budgte"] = json!("production");
        let (code, result) = fixture.generate(provider, &s, true, false);
        assert_eq!(code, 1, "{result}");
        let text = result.to_string();
        assert!(text.contains("compute.0.secret"), "{result}");
        let messages = result["diagnostics"].to_string();
        assert!(
            result["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("did you mean \"secrets\"?")),
            "{messages}"
        );
        assert!(text.contains("meta.budgte"), "{result}");
        assert!(text.contains("budget"), "{result}");
        assert_private(&result);

        let result = fixture.mcp(
            "dodeploy_generate",
            json!({"spec": s, "provider": provider}),
        );
        assert_eq!(result["status"], "error", "{result}");
        assert!(!fixture.dir.path().join(format!("out-{provider}")).exists());

        let valid = spec(json!({"env": {"ARBITRARY_NAME": "one", "another": "two"}}));
        let (code, result) = fixture.generate(provider, &valid, true, true);
        assert_eq!(code, 0, "{result}");
    }
}

#[test]
fn every_spec_object_rejects_unknown_fields() {
    let cases = [
        json!({"meta": {"name": "demo"}, "extra": 1}),
        json!({"meta": {"name": "demo", "extra": 1}}),
        spec(json!({"ports": [{"container": 80, "extra": 1}]})),
        spec(json!({"healthcheck": {
            "command": ["true"], "intervalSeconds": 1, "timeoutSeconds": 1,
            "retries": 1, "extra": 1
        }})),
        spec(json!({"secretMounts": [{"source": "a", "target": "/run/secrets/a", "extra": 1}]})),
        json!({"meta": {"name": "demo"}, "datastores": [
            {"name": "db", "engine": "postgres", "detected": true, "extra": 1}
        ]}),
        json!({"meta": {"name": "demo"}, "storage": [
            {"name": "data", "kind": "uploads", "source": "compose", "extra": 1}
        ]}),
        json!({"meta": {"name": "demo"}, "network": {
            "vpcCidr": "10.0.0.0/16", "availabilityZones": 2,
            "publicIngress": false, "loadBalancer": "none",
            "serviceDiscovery": false, "securityGroupRules": [], "extra": 1
        }}),
        json!({"meta": {"name": "demo"}, "network": {
            "vpcCidr": "10.0.0.0/16", "availabilityZones": 2,
            "publicIngress": false, "loadBalancer": "none",
            "serviceDiscovery": false,
            "securityGroupRules": [{"from": "a", "to": "b", "port": 80, "extra": 1}]
        }}),
        json!({"meta": {"name": "demo"}, "datastoreContracts": [
            {"name": "db", "extra": 1}
        ]}),
    ];
    for case in cases {
        let error = serde_json::from_value::<dodeploy::ir::ProjectIR>(case.clone())
            .expect_err(&format!("accepted unknown field: {case}"));
        assert!(error.to_string().contains("unknown field"), "{error}");
    }
}
