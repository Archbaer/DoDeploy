use dodeploy::compose::normalize_source;
use dodeploy::ir::{DiagnosticSeverity, ProjectIR, ProviderId, RenderResult};
use serde_json::json;

const PROVIDERS: [ProviderId; 3] = [ProviderId::Aws, ProviderId::Gcp, ProviderId::Azure];
const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn project(compute: serde_json::Value) -> ProjectIR {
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

fn output(result: &RenderResult) -> String {
    result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn local_registries_map_to_cloud_registries_and_preserve_digests() {
    for registry in [
        "localhost",
        "localhost:5000",
        "127.0.0.1:5000",
        "127.0.0.2:5000",
        "0.0.0.0:5000",
        "[::1]:5000",
        "[::1]",
    ] {
        for suffix in [
            ":2".to_string(),
            format!("@{DIGEST}"),
            format!(":2@{DIGEST}"),
        ] {
            let image = format!("{registry}/shop/api{suffix}");
            let ir = project(json!([{
                "name": "api", "source": "compose", "kind": "web", "image": image,
                "ports": [{"container": 3000, "host": 3000, "public": true}]
            }]));
            for provider in PROVIDERS {
                let result = render(&ir, provider);
                let all = output(&result);
                let compute = &result.files["compute.tf"];
                assert!(
                    !compute.contains(&format!("\"{image}\"")),
                    "{provider:?} retained {image}"
                );
                match provider {
                    ProviderId::Aws => {
                        assert!(all.contains("resource \"aws_ecr_repository\" \"api\""));
                        assert!(compute.contains(&format!(
                            "${{aws_ecr_repository.api.repository_url}}{suffix}"
                        )));
                    }
                    ProviderId::Gcp => {
                        assert!(all.contains("resource \"google_artifact_registry_repository\""));
                        assert!(compact(compute).contains("image=var.api_image"));
                        if suffix.contains('@') {
                            assert!(result.files["variables.tf"].contains(DIGEST));
                        }
                    }
                    ProviderId::Azure => {
                        assert!(all.contains("resource \"azurerm_container_registry\" \"main\""));
                        assert!(
                            compute.contains(&format!(
                                "${{azurerm_container_registry.main.login_server}}/api{suffix}"
                            )),
                            "{compute}"
                        );
                        assert!(compute.contains("azurerm_role_assignment.acr_pull"));
                        assert!(result.files["outputs.tf"].contains("container_registry_images"));
                    }
                }
            }
        }
    }
}

#[test]
fn published_registries_remain_direct_on_every_provider() {
    for image in [
        "nginx:1.27".to_string(),
        format!("ghcr.io/example/api@{DIGEST}"),
        "localhost.example.com:5000/shop/api:2".to_string(),
        "127.0.0.1.example.com/shop/api:2".to_string(),
        "registry:5000/localhost/api:2".to_string(),
        "[2001:db8::1]:5000/shop/api:2".to_string(),
    ] {
        let ir = project(json!([{
            "name": "api", "source": "compose", "kind": "web", "image": image
        }]));
        for provider in PROVIDERS {
            let all = output(&render(&ir, provider));
            assert!(
                all.contains(&format!("\"{image}\"")),
                "{provider:?}: {image}"
            );
            assert!(!all.contains("resource \"aws_ecr_repository\""), "{image}");
            assert!(
                !all.contains("resource \"azurerm_container_registry\""),
                "{image}"
            );
            assert!(
                !all.contains("resource \"google_artifact_registry_repository\""),
                "{image}"
            );
        }
    }
}

#[test]
fn azure_loopback_images_preserve_existing_repositories() {
    let ir = normalize_source(
        r#"
services:
  loopback:
    image: localhost:5000/shop/api:2
  existing:
    image: api:local
  other:
    image: 127.0.0.1:5000/team/worker:3
  duplicate:
    image: localhost:5000/other/worker:4
"#,
    )
    .unwrap()
    .ir;
    let result = render(&ir, ProviderId::Azure);
    let images: Vec<&str> = result.files["compute.tf"]
        .lines()
        .filter(|line| line.trim_start().starts_with("image"))
        .collect();
    assert_eq!(images.len(), 4, "{images:?}");
    assert!(images[1].contains("/api:local"), "{images:?}");
    let unique: std::collections::BTreeSet<_> = images
        .iter()
        .map(|line| {
            line.split("login_server}/")
                .nth(1)
                .unwrap()
                .split(':')
                .next()
                .unwrap()
        })
        .collect();
    assert_eq!(unique.len(), 4, "{images:?}");
}

fn port_project(ports: serde_json::Value, port: Option<&str>) -> ProjectIR {
    let mut env = json!({});
    if let Some(port) = port {
        env["PORT"] = json!(port);
    }
    project(json!([
        {"name": "orders", "source": "compose", "kind": "web", "ports": ports,
         "image": "ghcr.io/example/orders:1", "env": env,
         "healthcheck": {"command": ["CMD", "true"], "intervalSeconds": 30,
                         "timeoutSeconds": 5, "retries": 3}},
        {"name": "client", "source": "compose", "kind": "web",
         "image": "ghcr.io/example/client:1",
         "env": {"ORDERS_ENDPOINT": "http://orders:4001"}}
    ]))
}

fn assert_port(result: &RenderResult, provider: ProviderId, port: u16) {
    let compute = compact(&result.files["compute.tf"]);
    let expected = match provider {
        ProviderId::Gcp => format!("container_port={port}"),
        ProviderId::Azure => format!("target_port={port}"),
        ProviderId::Aws => unreachable!(),
    };
    assert!(
        compute.contains(&expected),
        "{provider:?}: expected {port}\n{compute}"
    );
}

#[test]
fn internal_ingress_prefers_declared_listening_port() {
    let ports = json!([
        {"container": 53, "protocol": "udp"},
        {"container": 9001},
        {"container": 4001}
    ]);
    for provider in [ProviderId::Gcp, ProviderId::Azure] {
        let result = render(&port_project(ports.clone(), Some("4001")), provider);
        assert_port(&result, provider, 4001);
        let compute = compact(&result.files["compute.tf"]);
        assert!(!compute.contains("container_port=9001"));
        assert!(!compute.contains("target_port=9001"));
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.contains("different port")
                    || d.message.contains("exposes ingress port")
                    || d.message.contains("reserved environment variable")),
            "{provider:?}: {:?}",
            result.diagnostics
        );
        if provider == ProviderId::Azure {
            assert!(compute.contains("external_enabled=false"));
            assert!(compute.contains("port=4001"));
        } else {
            assert!(compute.contains("INGRESS_TRAFFIC_INTERNAL_ONLY"));
            assert!(compute.contains("port=4001"));
        }

        let fallback = render(&port_project(ports.clone(), None), provider);
        assert_port(&fallback, provider, 9001);

        for invalid in ["0", "65536", "invalid", "-1"] {
            let result = render(&port_project(ports.clone(), Some(invalid)), provider);
            assert_port(&result, provider, 9001);
            assert!(
                result
                    .diagnostics
                    .iter()
                    .any(|d| d.message.contains("PORT")),
                "{provider:?}: {:?}",
                result.diagnostics
            );
        }

        for declared in [json!([]), ports.clone()] {
            let result = render(&port_project(declared.clone(), Some("5000")), provider);
            assert_port(&result, provider, 5000);
            if declared == ports {
                assert!(
                    result
                        .diagnostics
                        .iter()
                        .any(|d| d.message.contains("PORT")),
                    "{provider:?}: {:?}",
                    result.diagnostics
                );
            }
        }

        let public = json!([
            {"container": 4001},
            {"container": 8080, "host": 80, "public": true},
            {"container": 8081, "host": 81, "public": true}
        ]);
        let result = render(&port_project(public, Some("4001")), provider);
        assert_port(&result, provider, 8080);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.message.contains("8081") && d.message.contains("not exposed"))
        );
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.message.contains("PORT"))
        );
    }
}

#[test]
fn secret_listening_port_is_not_used_or_disclosed() {
    let mut ir = port_project(
        json!([{"container": 9001}, {"container": 4001}]),
        Some("4321"),
    );
    ir.compute[0].secrets.push("PORT".to_string());
    for provider in [ProviderId::Gcp, ProviderId::Azure] {
        let result = render(&ir, provider);
        assert_port(&result, provider, 9001);
        assert!(!output(&result).contains("4321"));
        for diagnostic in &result.diagnostics {
            assert!(!diagnostic.message.contains("4321"), "{diagnostic:?}");
        }
    }
}

#[test]
fn aws_retains_declared_container_ports() {
    let ir = port_project(
        json!([{"container": 9001}, {"container": 4001}]),
        Some("4001"),
    );
    let compute = compact(&render(&ir, ProviderId::Aws).files["compute.tf"]);
    assert!(compute.contains("containerPort=9001"));
    assert!(compute.contains("containerPort=4001"));
}
