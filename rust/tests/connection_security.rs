use std::fs;

use dodeploy::generate::{GenerateOptions, GenerateOutcome, generate_project};
use dodeploy::ir::ProviderId;
use serde_json::{Value, json};

struct Output {
    files: String,
    compute: String,
    variables: String,
    network: String,
    deferred: String,
    all: String,
}

fn generate(provider: ProviderId, env: Value) -> Output {
    let mut source = String::from(
        "name: shop\nservices:\n  web:\n    image: ghcr.io/example/web:1\n    environment:\n",
    );
    for (key, value) in env.as_object().unwrap() {
        source.push_str(&format!("      {key}: {}\n", value));
    }
    source.push_str(
        "  orders:\n    image: ghcr.io/example/orders:1\n    expose: ['4001']\n  db:\n    image: postgres:16\n    environment:\n      POSTGRES_DB: shop\n  cache:\n    image: redis:7\n",
    );
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("compose.yaml");
    fs::write(&input, source).unwrap();
    let outcome = generate_project(&GenerateOptions {
        compose_path: input.to_str(),
        spec_path: None,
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
            let get = |name: &str| files.get(name).cloned().unwrap_or_default();
            let joined = files.values().cloned().collect::<Vec<_>>().join("\n");
            let deferred = deferred.join("\n");
            let all = format!("{joined}\n{diagnostics:?}\n{deferred}");
            Output {
                compute: get("compute.tf"),
                variables: get("variables.tf"),
                network: get("network.tf"),
                files: joined,
                deferred,
                all,
            }
        }
        GenerateOutcome::Error { diagnostics, .. } => panic!("{provider:?}: {diagnostics:?}"),
    }
}

const PROVIDERS: [ProviderId; 3] = [ProviderId::Aws, ProviderId::Gcp, ProviderId::Azure];

#[test]
fn verified_tls_and_safe_connection_options_are_preserved() {
    for provider in PROVIDERS {
        let out = generate(
            provider,
            json!({
                "DATABASE_DSN": "postgres://app:SyntheticTlsSecret@db:5432/shop?sslmode=verify-full&application_name=checkout&connect_timeout=5"
            }),
        );
        assert!(
            out.files
                .contains("sslmode=verify-full&application_name=checkout&connect_timeout=5"),
            "{provider:?}: {}",
            out.all
        );
        assert!(!out.all.contains("SyntheticTlsSecret"));
        if provider != ProviderId::Gcp {
            assert!(out.files.contains("sslrootcert=/run/dodeploy-ca/ca.pem"));
            assert!(
                out.variables
                    .contains("variable \"dodeploy_database_ca_certificate\"")
            );
            assert!(out.compute.contains("DODEPLOY_DATABASE_CA_CERT"));
        }
    }
}

#[test]
fn unsupported_connection_options_require_manual_secrets() {
    for provider in PROVIDERS {
        let mut options = vec!["host=external.example.com", "password=SyntheticQuerySecret"];
        if provider != ProviderId::Gcp {
            options.push("sslmode=verify-full&sslmode=require");
        }
        for option in options {
            let out = generate(
                provider,
                json!({"DATABASE_DSN": format!("postgres://db:5432/shop?{option}")}),
            );
            assert!(!out.all.contains("SyntheticQuerySecret"), "{provider:?}");
            assert!(
                out.deferred.contains("DATABASE_DSN"),
                "{provider:?} {option}: {}",
                out.all
            );
        }
    }
}

#[test]
fn default_connections_do_not_add_certificate_inputs() {
    for provider in PROVIDERS {
        let out = generate(provider, json!({"DATABASE_DSN": "postgres://db:5432/shop"}));
        assert!(out.files.contains("postgres://"), "{provider:?}");
        assert!(!out.variables.contains("dodeploy_database_ca_certificate"));
        assert!(!out.variables.contains("dodeploy_external_egress_cidrs"));
    }
}

#[test]
fn aws_external_endpoints_get_scoped_configurable_egress() {
    let out = generate(
        ProviderId::Aws,
        json!({
            "DATABASE_DSN": "postgres://app:SyntheticExternal@payments.example.com:15432/ext",
            "CACHE_HOST": "cache.example.com",
            "CACHE_PORT": "6381",
            "BROKER_ENDPOINT": "amqps://broker:SyntheticBroker@mq.example.com/vhost",
            "REDIS_DSN": "redis://cache:6379"
        }),
    );
    for key in [
        "web|payments.example.com|15432",
        "web|cache.example.com|6381",
        "web|mq.example.com|5671",
    ] {
        assert!(out.network.contains(key), "{key}: {}", out.network);
        assert!(out.variables.contains(key), "{key}: {}", out.variables);
        assert!(out.deferred.contains(key), "{key}: {}", out.deferred);
    }
    assert!(!out.network.contains("web|cache|6379"));
    assert!(!out.all.contains("SyntheticExternal"));
    assert!(!out.all.contains("SyntheticBroker"));
    assert!(out.variables.contains("default     = {}"));
}

#[test]
fn aws_credential_free_datastore_urls_become_authenticated_secrets() {
    let out = generate(
        ProviderId::Aws,
        json!({
            "CACHE_ENDPOINT": "redis://cache",
            "DB_ENDPOINT": "postgres://db:5432/shop",
            "CUSTOM_DATABASE_URL": "postgres://db:5432/shop?application_name=custom"
        }),
    );
    assert!(
        out.compute
            .contains("rediss://:${urlencode(var.redis_password)}@"),
        "{}",
        out.compute
    );
    assert_eq!(
        out.compute.matches("postgres://dodeploy_app:").count(),
        2,
        "{}",
        out.compute
    );
    assert!(out.compute.contains("application_name=custom"));
    for key in ["CACHE_ENDPOINT", "DB_ENDPOINT", "CUSTOM_DATABASE_URL"] {
        assert!(
            !out.compute
                .contains(&format!("{{ name = \"{key}\", value =")),
            "{}",
            out.compute
        );
    }

    let ambiguous = generate(
        ProviderId::Aws,
        json!({
            "BOTH": "redis://cache,postgres://db:5432/shop",
            "WRONG": "mysql://db:3306/shop"
        }),
    );
    assert!(ambiguous.deferred.contains("\"BOTH\""), "{}", ambiguous.all);
    assert!(
        ambiguous.deferred.contains("\"WRONG\""),
        "{}",
        ambiguous.all
    );
    assert!(ambiguous.variables.contains("web_BOTH"));
    assert!(ambiguous.variables.contains("web_WRONG"));
}

#[test]
fn aws_standalone_ports_follow_corresponding_connection_urls() {
    let external = generate(
        ProviderId::Aws,
        json!({
            "DATABASE_URL": "postgres://external.example.com:15432/ext",
            "PGPORT": "15432",
            "DB_PORT": "15432",
            "REDIS_URL": "redis://cache:6379",
            "REDIS_PORT": "16379"
        }),
    );
    assert!(
        external
            .compute
            .contains("{ name = \"PGPORT\", value = \"15432\" }"),
        "{}",
        external.compute
    );
    assert!(
        external
            .compute
            .contains("{ name = \"DB_PORT\", value = \"15432\" }"),
        "{}",
        external.compute
    );
    assert!(
        external
            .compute
            .contains("{ name = \"REDIS_PORT\", value = \"6379\" }"),
        "{}",
        external.compute
    );

    let ambiguous = generate(
        ProviderId::Aws,
        json!({
            "DATABASE_URL": "postgres://db:5432/shop",
            "DB_URL": "postgres://external.example.com:15432/ext",
            "PGPORT": "15433"
        }),
    );
    assert!(
        ambiguous
            .compute
            .contains("{ name = \"PGPORT\", value = \"15433\" }"),
        "{}",
        ambiguous.compute
    );
    assert!(
        ambiguous.deferred.contains("\"PGPORT\""),
        "{}",
        ambiguous.all
    );
}

#[test]
fn ambiguous_file_connections_require_explicit_targets() {
    for provider in PROVIDERS {
        for env in [
            json!({
                "DATABASE_DSN_FILE": "/run/secrets/external_payments",
                "PAYMENTS_DB_HOST": "external.example.com"
            }),
            json!({"DATABASE_DSN_FILE": "/run/secrets/unknown"}),
            json!({
                "DATABASE_DSN_FILE": "/run/secrets/database_dsn",
                "PAYMENTS_DB_HOST": "external.example.com"
            }),
        ] {
            let out = generate(provider, env);
            assert!(
                !out.files.contains("postgres://"),
                "{provider:?}: {}",
                out.all
            );
            assert!(
                out.deferred.contains("DATABASE_DSN"),
                "{provider:?}: {}",
                out.all
            );
        }
    }
    for provider in [ProviderId::Aws, ProviderId::Azure] {
        for file in ["database_dsn", "db", "db_url"] {
            let out = generate(
                provider,
                json!({"DATABASE_DSN_FILE": format!("/run/secrets/{file}")}),
            );
            assert!(
                out.files.contains("postgres://"),
                "{provider:?} {file}: {}",
                out.all
            );
        }
    }
}
