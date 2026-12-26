use std::fs;

use dodeploy::generate::{GenerateOptions, GenerateOutcome, generate_project};
use dodeploy::ir::ProviderId;
use indexmap::IndexMap;
use serde_json::{Value, json};

const PROVIDERS: [ProviderId; 3] = [ProviderId::Aws, ProviderId::Gcp, ProviderId::Azure];

#[derive(Debug)]
struct Output {
    files: IndexMap<String, String>,
    deferred: String,
    all: String,
    error: bool,
}

impl Output {
    fn file(&self, name: &str) -> &str {
        self.files.get(name).map(String::as_str).unwrap_or("")
    }

    fn terraform(&self) -> String {
        self.files.values().cloned().collect::<Vec<_>>().join("\n")
    }
}

fn run(provider: ProviderId, source: &str, spec: bool) -> Output {
    let temp = tempfile::tempdir().unwrap();
    let input = temp
        .path()
        .join(if spec { "spec.json" } else { "compose.yaml" });
    fs::write(&input, source).unwrap();
    let path = input.to_str();
    let outcome = generate_project(&GenerateOptions {
        compose_path: if spec { None } else { path },
        spec_path: if spec { path } else { None },
        provider: Some(provider),
        budget: None,
        project_name: None,
        out_dir: temp.path().join("out").to_str().unwrap(),
        interview: false,
        preview: true,
    });
    match outcome {
        GenerateOutcome::Success {
            preview,
            diagnostics,
            deferred,
            ..
        } => {
            let files = preview.unwrap();
            let deferred = deferred.join("\n");
            let joined = files.values().cloned().collect::<Vec<_>>().join("\n");
            Output {
                all: format!("{joined}\n{diagnostics:?}\n{deferred}"),
                files,
                deferred,
                error: false,
            }
        }
        GenerateOutcome::Error { diagnostics, .. } => Output {
            files: IndexMap::new(),
            deferred: String::new(),
            all: format!("{diagnostics:?}"),
            error: true,
        },
    }
}

fn compose(provider: ProviderId, env: Value) -> Output {
    let mut source = String::from(
        "name: shop\nservices:\n  web:\n    image: ghcr.io/example/web:1\n    environment:\n",
    );
    for (key, value) in env.as_object().unwrap() {
        source.push_str(&format!("      {key}: {value}\n"));
    }
    source.push_str(
        "  orders:\n    image: ghcr.io/example/orders:1\n    expose: ['4001']\n  db:\n    image: postgres:16\n    environment:\n      POSTGRES_DB: shop\n  cache:\n    image: redis:7\n",
    );
    let out = run(provider, &source, false);
    assert!(!out.error, "{provider:?}: {}", out.all);
    out
}

fn service(name: &str, target: &str, env: Value, secrets: Value) -> Value {
    json!({
        "name": name,
        "source": "compose",
        "kind": "web",
        "target": target,
        "image": "public.ecr.aws/nginx/nginx:1.27",
        "ports": [{"container": 4001, "protocol": "tcp", "public": false}],
        "env": env,
        "secrets": secrets,
        "dependsOn": []
    })
}

fn spec(compute: Vec<Value>, discovery: bool) -> String {
    json!({
        "meta": {"name": "shop", "provider": "aws"},
        "compute": compute,
        "datastores": [{"name": "db", "engine": "postgres", "version": "16", "detected": true}],
        "network": {
            "vpcCidr": "10.0.0.0/16",
            "availabilityZones": 2,
            "publicIngress": false,
            "loadBalancer": "none",
            "serviceDiscovery": discovery,
            "securityGroupRules": []
        }
    })
    .to_string()
}

fn aws_spec(compute: Vec<Value>, discovery: bool) -> Output {
    let out = run(ProviderId::Aws, &spec(compute, discovery), true);
    assert!(!out.error, "{}", out.all);
    out
}

#[test]
fn hostname_only_references_enable_aws_discovery() {
    let out = compose(
        ProviderId::Aws,
        json!({"ORDERS_HOST": "orders", "ORDERS_PORT": "4001"}),
    );
    assert!(
        out.file("network.tf")
            .contains("resource \"aws_service_discovery_service\" \"orders\""),
        "{}",
        out.terraform()
    );
    assert!(out.file("compute.tf").contains("service_registries"));
    assert!(
        out.file("compute.tf")
            .contains("orders.${local.dodeploy_project}.local")
    );
    assert!(!out.deferred.contains("ORDERS_HOST"), "{}", out.deferred);

    let disabled = aws_spec(
        vec![
            service(
                "web",
                "fargate",
                json!({"ORDERS_ENDPOINT": "http://orders:4001"}),
                json!([]),
            ),
            service("orders", "fargate", json!({}), json!([])),
        ],
        false,
    );
    assert!(
        disabled.deferred.contains("ORDERS_ENDPOINT"),
        "{}",
        disabled.deferred
    );
}

#[test]
fn ec2_services_communicate_over_a_shared_docker_network() {
    let out = aws_spec(
        vec![
            service(
                "web",
                "ec2",
                json!({
                    "ORDERS_HOST": "orders",
                    "ORDERS_ENDPOINT": "http://orders:4001/api",
                    "ORDERS_ADDRESS": "orders:4001"
                }),
                json!([]),
            ),
            service(
                "orders",
                "ec2",
                json!({"WEB_ENDPOINT": "http://web:4001"}),
                json!([]),
            ),
        ],
        true,
    );
    let ec2 = out.file("ec2.tf");
    assert!(
        ec2.contains("docker network create --driver bridge dodeploy"),
        "{ec2}"
    );
    assert!(
        ec2.contains("--network dodeploy --network-alias 'web'"),
        "{ec2}"
    );
    assert!(
        ec2.contains("--network dodeploy --network-alias 'orders'"),
        "{ec2}"
    );
    assert!(ec2.contains("'ORDERS_HOST=orders'"), "{ec2}");
    assert!(ec2.contains("'ORDERS_ADDRESS=orders:4001'"), "{ec2}");
    assert!(ec2.contains("'WEB_ENDPOINT=http://web:4001'"), "{ec2}");
    assert!(!ec2.contains("dodeploy_project}.local"), "{ec2}");
    assert!(!out.deferred.contains("ORDERS_"), "{}", out.deferred);
    assert!(!out.deferred.contains("WEB_ENDPOINT"), "{}", out.deferred);

    let single = aws_spec(vec![service("web", "ec2", json!({}), json!([]))], false);
    assert!(!single.file("ec2.tf").contains("--network dodeploy"));
}

#[test]
fn app_runner_uses_service_urls_and_vpc_connectors_without_cycles() {
    let out = aws_spec(
        vec![
            service(
                "web",
                "apprunner",
                json!({
                    "ORDERS_HOST": "orders",
                    "ORDERS_PORT": "4001",
                    "ORDERS_ENDPOINT": "http://orders:4001/api",
                    "DB_HOST": "db",
                    "API_ENDPOINT": "http://api:4001"
                }),
                json!([]),
            ),
            service(
                "orders",
                "apprunner",
                json!({"WEB_ENDPOINT": "http://web:4001"}),
                json!([]),
            ),
            service("api", "fargate", json!({}), json!([])),
        ],
        true,
    );
    let apps = out.file("apprunner.tf");
    assert!(
        apps.contains("https://${aws_apprunner_service.orders.service_url}/api"),
        "{apps}"
    );
    assert!(apps.contains("\"ORDERS_PORT\" = \"443\""), "{apps}");
    assert!(
        apps.contains("https://${var.dodeploy_apprunner_web_host}"),
        "{apps}"
    );
    assert!(
        !apps.contains("aws_apprunner_service.web.service_url"),
        "{apps}"
    );
    assert!(
        apps.contains("http://api.${local.dodeploy_project}.local:4001"),
        "{apps}"
    );
    assert!(
        apps.contains("resource \"aws_apprunner_vpc_connector\" \"web\""),
        "{apps}"
    );
    assert!(
        !apps.contains("resource \"aws_apprunner_vpc_connector\" \"orders\""),
        "{apps}"
    );
    assert!(
        out.file("variables.tf")
            .contains("variable \"dodeploy_apprunner_web_host\""),
        "{}",
        out.file("variables.tf")
    );
    assert!(
        out.deferred.contains("dodeploy_apprunner_web_host"),
        "{}",
        out.deferred
    );
    let network = out.file("network.tf");
    assert!(network.contains("service_web|service_db|5432"), "{network}");
    assert!(
        network.contains("service_web|service_api|4001"),
        "{network}"
    );
}

#[test]
fn unreachable_aws_runtime_connections_are_deferred() {
    let out = aws_spec(
        vec![
            service(
                "web",
                "fargate",
                json!({"ORDERS_HOST": "orders", "ORDERS_ENDPOINT": "http://orders:4001"}),
                json!([]),
            ),
            service("orders", "ec2", json!({}), json!([])),
        ],
        true,
    );
    for key in ["ORDERS_HOST", "ORDERS_ENDPOINT"] {
        assert!(out.deferred.contains(key), "{key}: {}", out.deferred);
    }
    assert!(
        !out.file("compute.tf")
            .contains("orders.${local.dodeploy_project}.local")
    );
}

#[test]
fn long_aws_discovery_names_are_shortened_consistently() {
    let long = format!("orders-{}", "a".repeat(71));
    let other = format!("orders-{}", "b".repeat(71));
    let exact = "c".repeat(63);
    let out = aws_spec(
        vec![
            service(
                "web",
                "fargate",
                json!({
                    "LONG_HOST": long,
                    "OTHER_ENDPOINT": format!("http://{other}:4001"),
                    "EXACT_HOST": exact
                }),
                json!([]),
            ),
            service(&long, "fargate", json!({}), json!([])),
            service(&other, "fargate", json!({}), json!([])),
            service(&exact, "fargate", json!({}), json!([])),
        ],
        true,
    );
    let network = out.file("network.tf");
    let names: Vec<&str> = network
        .split("resource \"aws_service_discovery_service\"")
        .skip(1)
        .filter_map(|block| {
            block
                .lines()
                .find(|line| line.trim_start().starts_with("name "))
        })
        .filter_map(|line| line.split('"').nth(1))
        .collect();
    assert_eq!(names.len(), 4, "{network}");
    for name in &names {
        assert!(name.len() <= 63, "{name}");
    }
    assert!(names.contains(&exact.as_str()), "{names:?}");
    let shortened: Vec<_> = names
        .iter()
        .filter(|name| name.starts_with("orders-"))
        .collect();
    assert_eq!(shortened.len(), 2);
    assert_ne!(shortened[0], shortened[1]);
    for name in shortened {
        assert!(
            out.file("compute.tf")
                .contains(&format!("{name}.${{local.dodeploy_project}}.local")),
            "{}",
            out.file("compute.tf")
        );
    }
    // Preserve Terraform resource addresses for existing long service names.
    assert!(network.contains(&format!(
        "resource \"aws_service_discovery_service\" \"{long}\""
    )));

    let collision = aws_spec_error(vec![
        service("Orders_API", "fargate", json!({}), json!([])),
        service("orders-api", "fargate", json!({}), json!([])),
    ]);
    assert!(collision.contains("rename"), "{collision}");
}

fn aws_spec_error(compute: Vec<Value>) -> String {
    let out = run(ProviderId::Aws, &spec(compute, true), true);
    assert!(out.error, "{}", out.all);
    out.all
}

#[test]
fn common_connection_names_are_synthesized_as_secrets() {
    for provider in PROVIDERS {
        let out = compose(
            provider,
            json!({
                "DATABASE_URL": "postgres://admin:SyntheticDbSecret@db:5432/shop",
                "ORDERS_DATABASE_URL": "postgres://admin:SyntheticDbSecret@db:5432/shop",
                "ORDERS_DATABASE_URI": "postgres://db:5432/shop",
                "REDIS_URL": "redis://:SyntheticRedisSecret@cache:6379/2",
                "SESSION_REDIS_URL": "redis://cache:6379/3",
                "ORDERS_URL": "http://orders:4001/api"
            }),
        );
        let tf = out.terraform();
        for key in [
            "DATABASE_URL",
            "ORDERS_DATABASE_URL",
            "ORDERS_DATABASE_URI",
            "REDIS_URL",
            "SESSION_REDIS_URL",
            "ORDERS_URL",
        ] {
            assert!(tf.contains(key), "{provider:?} missing {key}\n{tf}");
            assert!(
                !out.deferred.contains(key),
                "{provider:?} deferred {key}\n{}",
                out.deferred
            );
            assert!(
                !out.file("variables.tf")
                    .contains(&format!("variable \"web_{key}\"")),
                "{provider:?} requests {key}"
            );
        }
        assert!(!out.all.contains("SyntheticDbSecret"), "{provider:?}");
        assert!(!out.all.contains("SyntheticRedisSecret"), "{provider:?}");
        assert!(tf.contains("/api"), "{provider:?}\n{tf}");
        assert!(!tf.contains("http://orders:4001"), "{provider:?}\n{tf}");
        match provider {
            ProviderId::Aws => {
                assert_eq!(
                    tf.matches("resource \"aws_secretsmanager_secret\"").count(),
                    6,
                    "{tf}"
                );
                assert!(tf.contains("http://orders.${local.dodeploy_project}.local:4001/api"));
            }
            ProviderId::Azure => {
                assert_eq!(tf.matches("\n  secret {").count(), 6, "{tf}");
                assert!(tf.contains(
                    "https://${local.container_app_prefix}-orders.internal.${azurerm_container_app_environment.main.default_domain}/api"
                ), "{tf}");
            }
            ProviderId::Gcp => {
                assert!(tf.contains("google_secret_manager_secret"), "{tf}");
            }
        }
    }
}

#[test]
fn empty_connection_aliases_and_manual_connections() {
    for provider in [ProviderId::Aws, ProviderId::Azure] {
        let out = compose(
            provider,
            json!({
                "DATABASE_URL": "",
                "REDIS_URL": "",
                "EXTERNAL_DATABASE_URL": "postgres://u:SyntheticExternal@db.example.com:5432/ext",
                "ORDERS_URL": "http://u:SyntheticService@orders:4001/api",
                "TOKEN_URL": "http://orders:4001/token",
                "QUERY_URL": "http://orders:4001/api?token=SyntheticQuery"
            }),
        );
        let tf = out.terraform();
        let host = if provider == ProviderId::Aws {
            "aws_db_instance.db.address"
        } else {
            "azurerm_postgresql_flexible_server.db.fqdn"
        };
        assert!(tf.contains(host), "{provider:?}\n{tf}");
        for secret in ["SyntheticExternal", "SyntheticService", "SyntheticQuery"] {
            assert!(!out.all.contains(secret), "{provider:?}: {secret}");
        }
        for key in [
            "EXTERNAL_DATABASE_URL",
            "ORDERS_URL",
            "TOKEN_URL",
            "QUERY_URL",
        ] {
            assert!(
                out.deferred.contains(key),
                "{provider:?}: {key}\n{}",
                out.deferred
            );
        }
        assert!(!out.deferred.contains("\"REDIS_URL\""), "{}", out.deferred);

        let empty = compose(provider, json!({"DATABASE_URL": "", "REDIS_URL": ""}));
        assert!(empty.terraform().contains(host), "{provider:?}");
        assert!(
            !empty.deferred.contains("DATABASE_URL") && !empty.deferred.contains("REDIS_URL"),
            "{provider:?}\n{}",
            empty.deferred
        );
    }
}

#[test]
fn prefixed_empty_connections_select_the_named_datastore() {
    for provider in [ProviderId::Aws, ProviderId::Azure] {
        let source = r#"
name: shop
services:
  web:
    image: ghcr.io/example/web:1
    environment:
      ORDERS_DATABASE_URL: ""
      CATALOG_DATABASE_URI: ""
      EXTERNAL_REDIS_URL: ""
  ordersdb:
    image: postgres:16
  catalogdb:
    image: postgres:16
  cache:
    image: redis:7
"#;
        let out = run(provider, source, false);
        assert!(!out.error, "{provider:?}: {}", out.all);
        let tf = out.terraform();
        assert!(tf.contains("ordersdb."), "{provider:?}\n{tf}");
        assert!(tf.contains("catalogdb."), "{provider:?}\n{tf}");
        assert!(
            out.deferred.contains("EXTERNAL_REDIS_URL"),
            "{provider:?}\n{}",
            out.deferred
        );
        assert!(
            !out.deferred.contains("ORDERS_DATABASE_URL"),
            "{}",
            out.deferred
        );
        assert!(
            !out.deferred.contains("CATALOG_DATABASE_URI"),
            "{}",
            out.deferred
        );
    }
}

#[test]
fn aws_split_credentials_use_the_restricted_application_user() {
    let out = compose(
        ProviderId::Aws,
        json!({
            "DB_HOST": "db",
            "DB_USER": "admin",
            "DB_PASSWORD": "SyntheticSplitSecret",
            "PGHOST": "db",
            "PGUSER": "admin",
            "PGPASSWORD": "SyntheticSplitSecret"
        }),
    );
    let tf = out.terraform();
    assert!(
        tf.contains("{ name = \"DB_USER\", value = \"dodeploy_app\" }"),
        "{tf}"
    );
    assert!(
        tf.contains("{ name = \"PGUSER\", value = \"dodeploy_app\" }"),
        "{tf}"
    );
    assert_eq!(
        tf.matches("secret_string = random_password.app_db.result")
            .count(),
        2,
        "{tf}"
    );
    assert!(
        tf.contains("resource \"random_password\" \"app_db\""),
        "{tf}"
    );
    assert!(!out.all.contains("SyntheticSplitSecret"));

    let external = compose(
        ProviderId::Aws,
        json!({
            "DB_HOST": "db.example.com",
            "DB_USER": "external",
            "DB_PASSWORD": "SyntheticSplitSecret"
        }),
    );
    assert!(
        external
            .terraform()
            .contains("{ name = \"DB_USER\", value = \"external\" }")
    );
    assert!(!external.terraform().contains("random_password.app_db"));

    let incomplete = compose(
        ProviderId::Aws,
        json!({"DB_HOST": "db", "DB_PASSWORD": "SyntheticSplitSecret"}),
    );
    assert!(
        incomplete.deferred.contains("DB_PASSWORD") && incomplete.deferred.contains("dodeploy_app"),
        "{}",
        incomplete.deferred
    );

    let ec2 = aws_spec(
        vec![service(
            "web",
            "ec2",
            json!({"DB_HOST": "db", "DB_USER": "admin", "DB_PASSWORD": "SyntheticSplitSecret"}),
            json!(["DB_PASSWORD"]),
        )],
        false,
    );
    assert!(ec2.deferred.contains("DB_USER"), "{}", ec2.deferred);
    assert!(!ec2.all.contains("SyntheticSplitSecret"));
}

#[test]
fn host_port_values_are_rewritten_on_every_provider() {
    for provider in PROVIDERS {
        let out = compose(
            provider,
            json!({
                "ORDERS_ADDRESS": "orders:4001",
                "DB_ADDRESS": "db:5432",
                "UPSTREAMS": "orders:4001, db:5432"
            }),
        );
        let tf = out.terraform();
        let (orders, db) = match provider {
            ProviderId::Aws => (
                "orders.${local.dodeploy_project}.local:4001",
                "${aws_db_instance.db.address}:5432",
            ),
            ProviderId::Gcp => (
                "${data.google_project.dodeploy.number}.${var.region}.run.app:443",
                "${google_sql_database_instance.db.private_ip_address}:5432",
            ),
            ProviderId::Azure => (
                ".internal.${azurerm_container_app_environment.main.default_domain}:443",
                "${azurerm_postgresql_flexible_server.db.fqdn}:5432",
            ),
        };
        assert!(tf.contains(orders), "{provider:?}\n{tf}");
        assert!(tf.contains(db), "{provider:?}\n{tf}");
        for key in ["ORDERS_ADDRESS", "DB_ADDRESS", "UPSTREAMS"] {
            assert!(
                !out.deferred.contains(key),
                "{provider:?}: {key}\n{}",
                out.deferred
            );
        }
        assert!(!tf.contains("\"orders:4001\""), "{provider:?}\n{tf}");
    }
}

#[test]
fn reference_diagnostics_cover_only_network_addresses() {
    for provider in PROVIDERS {
        let out = compose(
            provider,
            json!({
                "DB_USER": "orders",
                "DB_NAME": "orders",
                "SERVICE_LABEL": "orders",
                "PUBLIC_ENDPOINT": "https://example.com/orders",
                "LOCAL_ENDPOINT": "http://localhost:8080/health",
                "LOOPBACK_HOST": "127.0.0.1",
                "IPV6_ENDPOINT": "http://[::1]:8080",
                "REDIS_URL": "redis://:SyntheticMissing@missing-cache:6379",
                "MISSING_HOST": "missing-service",
                "HOST": "0.0.0.0"
            }),
        );
        for key in ["DB_USER", "DB_NAME", "SERVICE_LABEL", "PUBLIC_ENDPOINT"] {
            let flagged = out.deferred.lines().any(|line| {
                line.contains(&format!("\"{key}\""))
                    && (line.contains("refers to") || line.contains("retains a reference"))
            });
            assert!(!flagged, "{provider:?}: {key}\n{}", out.deferred);
        }
        for key in [
            "LOCAL_ENDPOINT",
            "LOOPBACK_HOST",
            "IPV6_ENDPOINT",
            "REDIS_URL",
            "MISSING_HOST",
        ] {
            assert!(
                out.deferred.contains(key),
                "{provider:?}: {key}\n{}",
                out.deferred
            );
        }
        assert!(
            !out.deferred.contains("\"HOST\""),
            "{provider:?}\n{}",
            out.deferred
        );
        assert!(!out.all.contains("SyntheticMissing"), "{provider:?}");
    }
}
