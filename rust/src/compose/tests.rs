use super::*;
use crate::ir::{ComputeKind, DiagnosticSeverity, DiagnosticStage, LoadBalancer, Protocol, Source};

#[test]
fn single_web_fixture() {
    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/single-web.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "l1-web");
    assert_eq!(normalized.ir.meta.source, Source::Compose);
    assert_eq!(normalized.ir.compute.len(), 1);
    let web = &normalized.ir.compute[0];
    assert_eq!(web.name, "web");
    assert_eq!(web.kind, ComputeKind::Web);
    assert_eq!(web.image.as_deref(), Some("nginx:1.27-alpine"));
    assert_eq!(
        web.ports,
        vec![Port {
            container: 80,
            host: Some(8080),
            protocol: Protocol::Tcp,
            public: true,
        }]
    );
    assert!(normalized.ir.network.public_ingress);
    assert_eq!(
        normalized.ir.network.load_balancer,
        LoadBalancer::Application
    );
    assert!(normalized.diagnostics.is_empty());
}

#[test]
fn anchors_profiles_merge_and_warning() {
    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/anchors-profiles.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "profiles");
    assert_eq!(normalized.ir.compute.len(), 1);
    let web = &normalized.ir.compute[0];
    assert_eq!(web.name, "web");
    assert_eq!(web.image.as_deref(), Some("nginx:1.27"));
    assert_eq!(web.ports[0].host, Some(8080));
    assert_eq!(normalized.diagnostics.len(), 1);
    assert_eq!(
        normalized.diagnostics[0].message,
        "service \"debug\" has profiles [debug] and is ignored; only default-profile services are deployed"
    );
    assert_eq!(normalized.diagnostics[0].stage, DiagnosticStage::Normalize);
    assert_eq!(
        normalized.diagnostics[0].severity,
        DiagnosticSeverity::Warning
    );
}

#[test]
fn multi_network_and_multiple_datastores() {
    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/multi-network.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "app");
    let names: Vec<&str> = normalized
        .ir
        .compute
        .iter()
        .map(|unit| unit.name.as_str())
        .collect();
    assert_eq!(names, vec!["frontend", "backend"]);
    assert_eq!(normalized.ir.compute[0].kind, ComputeKind::Web);
    assert_eq!(normalized.ir.compute[1].kind, ComputeKind::Worker);
    assert!(normalized.diagnostics.is_empty());

    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/multiple-datastores.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "data-stack");
    assert_eq!(normalized.ir.compute.len(), 1);
    assert_eq!(normalized.ir.compute[0].name, "api");
    assert_eq!(
        normalized
            .ir
            .datastores
            .iter()
            .map(|entry| (entry.name.as_str(), entry.engine, entry.version.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            ("pg", DatastoreEngine::Postgres, Some("16")),
            ("mysql", DatastoreEngine::Mysql, Some("8.0")),
            ("cache", DatastoreEngine::Redis, Some("7")),
        ]
    );
    let rules = &normalized.ir.network.security_group_rules;
    assert_eq!(rules.len(), 3);
    assert_eq!(rules[0].from, "api");
    assert_eq!(rules[0].to, "pg");
    assert_eq!(rules[0].port, 5432);
    assert_eq!(rules[1].port, 3306);
    assert_eq!(rules[2].port, 6379);
    assert!(normalized.ir.network.service_discovery);
}

#[test]
fn edge_port_forms_volumes_and_env() {
    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/edge/port-forms.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "ports");
    let ports = &normalized.ir.compute[0].ports;
    assert_eq!(ports.len(), 3);
    assert_eq!(
        (ports[0].container, ports[0].host, ports[0].public),
        (80, Some(8080), true)
    );
    assert_eq!(
        (ports[1].container, ports[1].host, ports[1].public),
        (90, Some(9090), false)
    );
    assert_eq!(
        (ports[2].container, ports[2].host, ports[2].public),
        (80, None, false)
    );
    assert_eq!(normalized.diagnostics.len(), 1);
    assert_eq!(
        normalized.diagnostics[0].message,
        "service \"app\": port bound to host IP \"127.0.0.1\" is not publicly reachable; generated config keeps it internal"
    );

    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/edge/volume-forms.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "volume-forms");
    assert_eq!(normalized.ir.storage.len(), 1);
    assert_eq!(normalized.ir.storage[0].name, "named");
    assert_eq!(normalized.ir.storage[0].shared_by, vec!["app"]);
    assert_eq!(
        normalized
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>(),
        vec![
            "service \"app\": volume \"./host\" is not a named Compose volume; bind mounts are not mapped to cloud storage",
            "service \"app\": volume \"/scratch\" is not a named Compose volume; bind mounts are not mapped to cloud storage",
        ]
    );

    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/edge/env-shapes.yaml"
    ))
    .unwrap();
    let env = &normalized.ir.compute[0].env;
    assert_eq!(
        env.iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>(),
        vec![("A", "one=two"), ("EMPTY", ""), ("BARE", "")]
    );
}

#[test]
fn invalid_shape_returns_parse_error() {
    let diagnostics = normalize_source(include_str!(
        "../../../tests/compose/fixtures/invalid-shape.yaml"
    ))
    .err()
    .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].stage, DiagnosticStage::Parse);
    assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
    assert_eq!(
        diagnostics[0].message,
        "not a valid compose file — services: Invalid input: expected record, received undefined"
    );
}

#[test]
fn invalid_port_returns_normalize_validation_error() {
    let diagnostics = normalize_source(include_str!(
        "../../../tests/compose/fixtures/edge/invalid-port.yaml"
    ))
    .err()
    .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].stage, DiagnosticStage::Normalize);
    assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
    assert_eq!(
        diagnostics[0].message,
        "normalized IR failed validation: compute.0.ports.0.host: Too big: expected number to be <=65535"
    );
}

#[test]
fn secret_sentinels_and_healthcheck() {
    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/edge/secret-sentinels.yaml"
    ))
    .unwrap();
    assert_eq!(normalized.ir.meta.name, "secrets");
    let app = &normalized.ir.compute[0];
    assert_eq!(
        app.env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("API_TOKEN", "TEST_ONLY_TOKEN_SENTINEL"),
            ("PASSWORD", "TEST_ONLY_PASSWORD_SENTINEL"),
        ]
    );
    assert_eq!(app.secrets, vec!["API_TOKEN", "PASSWORD"]);
    assert!(normalized.diagnostics.is_empty());

    let source = include_str!("../../../tests/compose/fixtures/edge/healthcheck.yaml");
    let diagnostics = normalize_source(source).err().unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
    assert_eq!(
        diagnostics[0].message,
        "service \"app\": cannot parse healthcheck interval; value omitted"
    );

    let valid = source.replace("interval: invalid", "interval: 30s");
    let normalized = normalize_source(&valid).unwrap();
    let healthcheck = normalized.ir.compute[0].healthcheck.as_ref().unwrap();
    assert_eq!(healthcheck.command, vec!["CMD", "true"]);
    assert_eq!(healthcheck.interval_seconds, 30);
    assert_eq!(healthcheck.timeout_seconds, 5);
    assert_eq!(healthcheck.retries, 3);
    assert!(normalized.diagnostics.is_empty());
}

#[test]
fn memory_and_duration_helpers() {
    assert_eq!(memory_to_mb("512M"), Some(512.0));
    assert_eq!(memory_to_mb("512MB"), Some(512.0));
    assert_eq!(memory_to_mb("2G"), Some(2048.0));
    assert_eq!(memory_to_mb("1024K"), Some(1.0));
    assert_eq!(memory_to_mb("banana"), None);
    assert_eq!(duration_to_seconds("30s"), Some(30.0));
    assert_eq!(duration_to_seconds("1m30s"), Some(90.0));
    assert_eq!(duration_to_seconds("500ms"), Some(1.0));
    assert_eq!(duration_to_seconds("1.5s"), Some(2.0));
    assert_eq!(duration_to_seconds("1h30m45s"), Some(5445.0));
    assert_eq!(duration_to_seconds("bad30s"), None);
    assert_eq!(duration_to_seconds("-10s"), None);
}

#[test]
fn restricted_host_bindings_trim_and_stay_private() {
    let yaml = r#"
name: bindings
services:
  app:
    image: nginx:1.27
    ports:
      - " 8080:80 "
      - " 127.0.0.1:8081:81"
      - "LOCALHOST:8082:82"
      - "[::ffff:127.0.0.1]:8083:83"
      - target: 84
        published: 8084
        host_ip: " 127.0.0.1 "
      - target: 85
        published: 8085
        host_ip: " 0.0.0.0 "
"#;
    let normalized = normalize_source(yaml).unwrap();
    let ports = &normalized.ir.compute[0].ports;
    assert_eq!(ports.len(), 6);
    assert_eq!(
        (ports[0].container, ports[0].host, ports[0].public),
        (80, Some(8080), true)
    );
    for port in &ports[1..5] {
        assert!(!port.public, "expected private port {port:?}");
        assert!(port.host.is_some());
    }
    assert_eq!(
        (ports[5].container, ports[5].host, ports[5].public),
        (85, Some(8085), true)
    );
    let warnings: Vec<&str> = normalized
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert!(warnings[0].contains("\"127.0.0.1\""));
    assert!(warnings[1].contains("\"localhost\""));
    assert!(warnings[2].contains("[::ffff:127.0.0.1]"));
    assert!(warnings[3].contains("\"127.0.0.1\""));
}

#[test]
fn build_object_defaults_context_and_accepts_args_forms() {
    let yaml = r#"
name: builds
services:
  object:
    build:
      dockerfile: Dockerfile
      args:
        FOO: bar
        DEBUG: true
  list:
    build:
      context: ./ctx
      args: ["FOO=bar", "BAZ"]
"#;
    let normalized = normalize_source(yaml).unwrap();
    assert_eq!(normalized.ir.compute[0].build_context.as_deref(), Some("."));
    assert_eq!(
        normalized.ir.compute[1].build_context.as_deref(),
        Some("./ctx")
    );
    assert_eq!(
        normalized
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>(),
        vec![
            "service \"object\": unsupported Compose fields are ignored: \"build.dockerfile\", \"build.args\"",
            "service \"list\": unsupported Compose field \"build.args\" is ignored",
        ]
    );

    let diagnostics = normalize_source(
        "services:\n  app:\n    image: nginx\n    build:\n      args:\n        FOO: .inf\n",
    )
    .err()
    .unwrap();
    assert_eq!(diagnostics[0].stage, DiagnosticStage::Parse);
}

#[test]
fn non_finite_and_out_of_range_numerics_are_rejected() {
    let cases = [
        (
            "services:\n  app:\n    image: nginx\n    environment: {A: .inf}\n",
            DiagnosticStage::Parse,
        ),
        (
            "services:\n  app:\n    image: nginx\n    ports: [.inf]\n",
            DiagnosticStage::Parse,
        ),
        (
            "services:\n  app:\n    image: nginx\n    ports:\n      - target: 80\n        published: .inf\n",
            DiagnosticStage::Parse,
        ),
        (
            "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          cpus: .inf\n",
            DiagnosticStage::Parse,
        ),
        (
            "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: .inf\n",
            DiagnosticStage::Parse,
        ),
        (
            "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: 9007199254740992\n",
            DiagnosticStage::Parse,
        ),
        (
            "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          cpus: \"Infinity\"\n",
            DiagnosticStage::Normalize,
        ),
        (
            "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          memory: 9007199254740992M\n",
            DiagnosticStage::Normalize,
        ),
        (
            "services:\n  app:\n    image: nginx\n    healthcheck:\n      interval: 4294967296s\n",
            DiagnosticStage::Normalize,
        ),
        (
            "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: 5000000000\n",
            DiagnosticStage::Normalize,
        ),
    ];
    for (yaml, expected_stage) in cases {
        let diagnostics = normalize_source(yaml)
            .err()
            .unwrap_or_else(|| panic!("expected failure for {yaml}"));
        assert_eq!(diagnostics[0].stage, expected_stage, "{yaml}");
    }

    let retry_error = normalize_source(
        "services:\n  app:\n    image: nginx\n    healthcheck:\n      retries: 9007199254740992\n",
    )
    .err()
    .unwrap();
    assert!(
        retry_error[0]
            .message
            .contains("Too big: expected int to be <=9007199254740991"),
        "{}",
        retry_error[0].message
    );

    let memory_error = normalize_source(
        "services:\n  app:\n    image: nginx\n    deploy:\n      resources:\n        limits:\n          memory: 9007199254740992M\n",
    )
    .err()
    .unwrap();
    assert!(
        memory_error[0]
            .message
            .contains("compute.0.memoryMb: Too big: expected int to be <=9007199254740991"),
        "{}",
        memory_error[0].message
    );
}

#[test]
fn numeric_scalars_stringify_like_javascript() {
    let yaml = r#"
name: numbers
services:
  app:
    image: nginx:1.27
    environment:
      BIG: 12345678901234567890
      SMALL: 0.0000001
      EXP: 1e21
      NEG: -0.0000001
      ZERO: -0.0
      MICRO: 0.000001
      HUGE: 1e20
"#;
    let normalized = normalize_source(yaml).unwrap();
    let env = &normalized.ir.compute[0].env;
    let values: Vec<(&str, &str)> = env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("BIG", "12345678901234567000"),
            ("SMALL", "1e-7"),
            ("EXP", "1e+21"),
            ("NEG", "-1e-7"),
            ("ZERO", "0"),
            ("MICRO", "0.000001"),
            ("HUGE", "100000000000000000000"),
        ]
    );
    assert_eq!(
        f64_to_js_string(9_007_199_254_740_992.0),
        "9007199254740992"
    );
}

#[test]
fn radix_js_to_number_uses_double_semantics() {
    assert_eq!(
        js_to_number("0xFFFFFFFFFFFFFFFF"),
        18_446_744_073_709_551_616.0
    );
    assert_eq!(
        f64_to_js_string(js_to_number("0xFFFFFFFFFFFFFFFF")),
        "18446744073709552000"
    );
    assert_eq!(js_to_number("0b1111"), 15.0);
    assert_eq!(js_to_number("0o777"), 511.0);
    assert!(js_to_number("0x").is_nan());
    assert!(js_to_number("0x1g").is_nan());
    assert_eq!(js_to_number(" 0x10 "), 16.0);
}

#[test]
fn environment_keys_follow_js_object_order_and_null_key_is_empty() {
    let yaml = r#"
name: env-order
services:
  app:
    image: nginx:1.27
    environment:
      "2": two
      b: bee
      "10": ten
      "01": leading
      "1": one
      "4294967295": not-index
      "4294967294": index-max
"#;
    let normalized = normalize_source(yaml).unwrap();
    let keys: Vec<&str> = normalized.ir.compute[0]
        .env
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec!["1", "2", "10", "4294967294", "b", "01", "4294967295"]
    );

    let normalized = normalize_source(
        "services:\n  app:\n    image: nginx\n    environment: [\"2=x\", \"b=y\", \"1=z\"]\n",
    )
    .unwrap();
    let keys: Vec<&str> = normalized.ir.compute[0]
        .env
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["1", "2", "b"]);

    let diagnostics = normalize_source(
        "services:\n  app:\n    image: nginx\n    environment:\n      null: value\n",
    )
    .err()
    .unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("invalid environment variable name \"\""))
    );
}

#[test]
fn minishop_expose_contracts_and_app_topology() {
    let normalized = normalize_source(include_str!(
        "../../../tests/compose/fixtures/minishop.yaml"
    ))
    .unwrap();
    let (unsupported, remaining): (Vec<_>, Vec<_>) = normalized
        .diagnostics
        .iter()
        .partition(|diagnostic| diagnostic.message.contains(": unsupported Compose field"));
    assert_eq!(unsupported.len(), 7, "{unsupported:?}");
    assert!(unsupported.iter().all(|diagnostic| diagnostic.severity
        == DiagnosticSeverity::Warning
        && !diagnostic.is_manual_requirement()
        && diagnostic.message.contains("\"restart\"")));
    assert_eq!(remaining.len(), 3, "{:?}", normalized.diagnostics);
    assert!(
        remaining
            .iter()
            .all(|diagnostic| diagnostic.is_manual_requirement())
    );
    let ir = &normalized.ir;
    assert_eq!(
        ir.compute
            .iter()
            .map(|unit| unit.name.as_str())
            .collect::<Vec<_>>(),
        vec!["proxy", "gateway", "orders", "inventory", "notifications"]
    );
    assert!(ir.compute.iter().all(|unit| unit.kind == ComputeKind::Web));
    let gateway = ir
        .compute
        .iter()
        .find(|unit| unit.name == "gateway")
        .unwrap();
    assert_eq!(gateway.ports.len(), 1);
    assert_eq!(
        (
            gateway.ports[0].container,
            gateway.ports[0].host,
            gateway.ports[0].public
        ),
        (3000, None, false)
    );
    let orders = ir
        .compute
        .iter()
        .find(|unit| unit.name == "orders")
        .unwrap();
    assert!(orders.secrets.contains(&"DATABASE_DSN_FILE".to_string()));
    assert!(orders.secrets.contains(&"REDIS_DSN_FILE".to_string()));
    assert!(orders.depends_on.contains(&"inventory".to_string()));
    let postgres = ir
        .datastores
        .iter()
        .find(|item| item.name == "orders-db")
        .unwrap();
    assert_eq!(postgres.engine, DatastoreEngine::Postgres);
    let contract = ir
        .datastore_contracts
        .iter()
        .find(|item| item.name == "orders-db")
        .unwrap();
    assert_eq!(contract.username.as_deref(), Some("orders"));
    assert_eq!(contract.database.as_deref(), Some("orders"));
    let rules: Vec<(&str, &str, u16)> = ir
        .network
        .security_group_rules
        .iter()
        .map(|rule| (rule.from.as_str(), rule.to.as_str(), rule.port))
        .collect();
    for expected in [
        ("proxy", "gateway", 3000),
        ("gateway", "orders", 3001),
        ("gateway", "inventory", 3002),
        ("gateway", "notifications", 3003),
        ("orders", "inventory", 3002),
        ("orders", "orders-db", 5432),
        ("orders", "redis", 6379),
        ("inventory", "redis", 6379),
        ("notifications", "redis", 6379),
    ] {
        assert!(
            rules.contains(&expected),
            "missing rule {expected:?} in {rules:?}"
        );
    }
    let proxy = ir.compute.iter().find(|unit| unit.name == "proxy").unwrap();
    assert_eq!(
        crate::topology::healthcheck_path(proxy).as_deref(),
        Some("/readyz")
    );
}

#[test]
fn dsn_and_credentialed_url_env_keys_are_secrets() {
    let yaml = r#"
name: dsn-secrets
services:
  app:
    image: alpine:3.20
    environment:
      DATABASE_DSN: postgres://app:hunter2@db/app
      REDIS_URI: redis://:hunter3@cache:6379
      CONNECTION_STRING: Server=db;Password=hunter4
      SAFE_ENDPOINT: http://api:3000
      CREDENTIAL_LINK: http://user:hunter5@api:3000/health
"#;
    let normalized = normalize_source(yaml).unwrap();
    let secrets = &normalized.ir.compute[0].secrets;
    for key in [
        "DATABASE_DSN",
        "REDIS_URI",
        "CONNECTION_STRING",
        "CREDENTIAL_LINK",
    ] {
        assert!(
            secrets.contains(&key.to_string()),
            "missing {key}: {secrets:?}"
        );
    }
    assert!(!secrets.contains(&"SAFE_ENDPOINT".to_string()));
}

#[test]
fn zero_port_env_reference_does_not_emit_invalid_rule() {
    let yaml = r#"
name: zero-port
services:
  api:
    image: nginx:1.27
  web:
    image: nginx:1.27
    ports: ["8080:80"]
    environment:
      API_URL: http://api:0
"#;
    let normalized = normalize_source(yaml).unwrap();
    assert!(
        normalized
            .ir
            .network
            .security_group_rules
            .iter()
            .all(|rule| rule.port > 0)
    );
}

#[test]
fn labels_override_service_role_and_invalid_label_warns() {
    let yaml = r#"
name: labels
services:
  jobs:
    image: alpine:3.20
    expose: ["9000"]
    labels:
      dodeploy.role: worker
  api:
    image: alpine:3.20
    labels:
      dodeploy.ingress: "true"
  bad:
    image: alpine:3.20
    labels:
      dodeploy.ingress: maybe
"#;
    let normalized = normalize_source(yaml).unwrap();
    let kinds: Vec<ComputeKind> = normalized.ir.compute.iter().map(|unit| unit.kind).collect();
    assert_eq!(
        kinds,
        vec![ComputeKind::Worker, ComputeKind::Web, ComputeKind::Worker]
    );
    assert_eq!(normalized.diagnostics.len(), 1);
    assert!(
        normalized.diagnostics[0]
            .message
            .contains("dodeploy.ingress")
    );
}
