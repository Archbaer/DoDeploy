use super::*;
use crate::ir::Budget;

fn ir(yaml: &str, production: bool) -> ProjectIR {
    let mut ir = crate::compose::normalize_source(yaml)
        .unwrap_or_else(|errors| panic!("{errors:?}"))
        .ir;
    if production {
        ir.meta.budget = Budget::Production;
    }
    ir
}

fn generate(yaml: &str, production: bool) -> RenderResult {
    render(&ir(yaml, production))
}

fn all(result: &RenderResult) -> String {
    result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

fn block<'a>(result: &'a RenderResult, kind: &str, label: &str) -> &'a str {
    let header = format!("resource \"{kind}\" \"{label}\" {{");
    for file in result.files.values() {
        if let Some(start) = file.find(&header) {
            let rest = &file[start..];
            let end = rest.find("\n}").map(|i| i + 2).unwrap_or(rest.len());
            return &rest[..end];
        }
    }
    panic!("missing {header}\n{}", all(result));
}

fn secrets(result: &RenderResult) -> Vec<&str> {
    result.files["compute.tf"]
        .lines()
        .filter(|line| line.trim_start().starts_with("secret_data"))
        .collect()
}

fn no_errors(result: &RenderResult) {
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn local_builds_require_published_images_and_preserve_digests() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let yaml = format!(
        r#"
services:
  local:
    image: minishop/local:dev
    build: .
    ports: ["8080:80"]
  pinned:
    image: localhost:5000/team/app@{digest}
    build: .
    ports: ["8081:80"]
  buildonly:
    build: .
    ports: ["8082:80"]
  public:
    image: bitnami/nginx@{digest}
    ports: ["8083:80"]
  published:
    image: ghcr.io/acme/app@{digest}
    build: .
    ports: ["8084:80"]
"#
    );
    let result = generate(&yaml, false);
    no_errors(&result);
    for name in ["local", "pinned", "buildonly"] {
        assert!(
            block(&result, "google_cloud_run_v2_service", name)
                .contains(&format!("var.{name}_image"))
        );
        assert!(result.files["variables.tf"].contains(&format!("variable \"{name}_image\"")));
        assert!(result.files["compute.tf"].contains(&format!("set TF_VAR_{name}_image")));
    }
    assert!(!all(&result).contains("image = \"minishop/local:dev\""));
    assert!(
        block(&result, "google_cloud_run_v2_service", "public")
            .contains(&format!("bitnami/nginx@{digest}"))
    );
    assert!(
        block(&result, "google_cloud_run_v2_service", "published")
            .contains(&format!("ghcr.io/acme/app@{digest}"))
    );
    assert!(result.files["variables.tf"].contains(&format!("@{digest}")));
    assert!(result.files["compute.tf"].contains("google_artifact_registry_repository"));
    assert!(!result.files["variables.tf"].contains("variable \"public_image\""));
}

#[test]
fn database_connections_follow_original_urls_and_dependencies() {
    let result = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:80"]
    depends_on: [first-db, second-db, first-cache, second-cache]
    environment:
      DATABASE_DSN: postgres://second:topsecret@second-db:5432/second?application_name=api
      REDIS_DSN: redis://second-cache:6379/2
  worker:
    image: nginx
    depends_on: [first-db]
    environment:
      DATABASE_URL: ""
  first-db: { image: mysql:8.0 }
  second-db:
    image: postgres:16
    environment: { POSTGRES_USER: second, POSTGRES_DB: second }
  first-cache: { image: redis:7 }
  second-cache: { image: redis:7 }
"#,
        false,
    );
    no_errors(&result);
    let values = secrets(&result).join("\n");
    assert!(
        values.contains("google_sql_database_instance.second-db.private_ip_address"),
        "{values}"
    );
    assert!(values.contains("postgres://second:"), "{values}");
    assert!(values.contains("/second?application_name=api"), "{values}");
    assert!(
        values.contains("google_redis_instance.second-cache.host"),
        "{values}"
    );
    assert!(
        !values.contains("google_redis_instance.first-cache.host"),
        "{values}"
    );
    assert!(values.contains("mysql://root:"), "{values}");
    assert!(!all(&result).contains("topsecret"));
    assert!(block(&result, "google_sql_database", "second-db").contains("\"second\""));
    assert!(block(&result, "google_sql_user", "second-db").contains("\"second\""));
    assert!(
        block(&result, "google_cloud_run_v2_service", "api").contains("google_sql_user.second-db")
    );
}

#[test]
fn external_ambiguous_and_unspecified_connections_are_deferred() {
    let result = generate(
        r#"
services:
  external:
    image: nginx
    ports: ["8080:80"]
    depends_on: [one]
    environment:
      DATABASE_URL: postgres://user:external-secret@db.example.com/app
  ambiguous:
    image: nginx
    ports: ["8081:80"]
    depends_on: [one, two]
    environment:
      DATABASE_URL: ""
  independent:
    image: nginx
    ports: ["8082:80"]
    environment:
      DATABASE_URL: ""
  mismatch:
    image: nginx
    ports: ["8083:80"]
    environment:
      DATABASE_URL: postgres://other@one/app
  override:
    image: nginx
    ports: ["8084:80"]
    environment:
      DATABASE_URL: postgres://one/app?host=db.example.com
  one:
    image: postgres:16
    environment: { POSTGRES_USER: postgres }
  two: { image: postgres:16 }
"#,
        false,
    );
    no_errors(&result);
    let values = secrets(&result);
    assert_eq!(values.len(), 5, "{values:?}");
    let unique: IndexSet<_> = values
        .iter()
        .map(|v| v.split('=').nth(1).unwrap().trim())
        .collect();
    assert_eq!(unique.len(), 5);
    for value in values {
        assert!(value.contains("var."), "{value}");
        assert!(!value.contains("google_sql_database_instance"), "{value}");
    }
    assert_eq!(
        result.files["compute.tf"]
            .lines()
            .filter(
                |l| l.starts_with("# TODO(dodeploy)") && l.contains("sensitive Terraform variable")
            )
            .count(),
        5
    );
    assert!(!all(&result).contains("external-secret"));
}

#[test]
fn secrets_are_isolated_and_file_secrets_are_mounted() {
    let result = generate(
        r#"
services:
  a-b:
    image: nginx
    ports: ["8080:80"]
    environment:
      C_TOKEN: first-secret-value
      API_TOKEN_FILE: /run/secrets/api_token
      API_TOKEN: second-secret-value
  a:
    image: nginx
    ports: ["8081:80"]
    environment:
      b_C_TOKEN: third-secret-value
      DATABASE_DSN_FILE: /run/secrets/database_dsn
      REDIS_DSN_FILE: /run/secrets/redis_dsn
    depends_on: [db, cache]
  db: { image: postgres:16 }
  cache: { image: redis:7 }
"#,
        false,
    );
    no_errors(&result);
    let output = all(&result);
    for secret in [
        "first-secret-value",
        "second-secret-value",
        "third-secret-value",
    ] {
        assert!(!output.contains(secret));
    }
    let variables: Vec<_> = result.files["variables.tf"]
        .lines()
        .filter(|l| l.starts_with("variable ") && l.contains("_secret"))
        .collect();
    assert_eq!(variables.len(), 4, "{variables:?}");
    assert_eq!(variables.iter().collect::<IndexSet<_>>().len(), 4);

    let first = block(&result, "google_cloud_run_v2_service", "a-b");
    assert!(first.contains("\"/run/secrets/api_token\""));
    assert!(first.contains("\"/run/secrets\""));
    assert_eq!(first.matches("\"API_TOKEN\"").count(), 1);

    let second = block(&result, "google_cloud_run_v2_service", "a");
    assert_eq!(second.matches("volume_mounts {").count(), 2);
    assert!(second.contains("/run/dodeploy-secrets/"));
    assert!(second.contains("\"DATABASE_DSN_FILE\""));
    assert!(result.files["compute.tf"].contains("confirm the application reads the updated path"));

    let compute = &result.files["compute.tf"];
    let grants = compute
        .matches("roles/secretmanager.secretAccessor")
        .count();
    assert_eq!(grants, 6);
    assert!(compute.contains("google_service_account.a-b.member"));
    assert!(!compute.contains("allUsers"));
}

#[test]
fn unmountable_file_secrets_emit_deferred_translation() {
    let result = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:80"]
    environment:
      API_TOKEN_FILE: /run/secrets/../token
"#,
        false,
    );
    no_errors(&result);
    let compute = &result.files["compute.tf"];
    assert!(compute.contains("# TODO(dodeploy)"));
    assert!(compute.contains("translated to environment variable"));
    assert!(block(&result, "google_cloud_run_v2_service", "api").contains("\"API_TOKEN\""));

    let conflict = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:80"]
    environment:
      API_TOKEN_FILE: /run/secrets/../token
      API_TOKEN: value
"#,
        false,
    );
    assert!(conflict.diagnostics.iter().any(|d| {
        d.severity == DiagnosticSeverity::Error && d.message.contains("conflicting secret values")
    }));
}

#[test]
fn hostname_and_port_variables_resolve_to_deployed_endpoints() {
    let result = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:3000"]
    environment:
      PORT: "3000"
      DB_HOST: db
      DB_PORT: "5432"
      CACHE_HOST: cache
      CACHE_PORT: "6379"
      BACKEND_HOST: backend_api
      BACKEND_PORT: "4000"
      EXTERNAL_HOST: db.example.com
      EXTERNAL_PORT: "1234"
      SELF_ENDPOINT: http://api:3000/self
  backend_api:
    image: nginx
    expose: ["4000"]
  db: { image: mysql:8.0 }
  cache: { image: redis:7 }
"#,
        false,
    );
    no_errors(&result);
    let api = block(&result, "google_cloud_run_v2_service", "api");
    assert!(api.contains("google_sql_database_instance.db.private_ip_address"));
    assert!(api.contains("\"3306\""));
    assert!(api.contains("google_redis_instance.cache.host"));
    assert!(api.contains("google_redis_instance.cache.port"));
    assert!(api.contains("backend-api-${data.google_project.dodeploy.number}"));
    assert!(api.contains("\"443\""));
    assert!(api.contains("\"db.example.com\""));
    assert!(api.contains("\"1234\""));
    assert!(!api.contains("\"PORT\""));
    assert!(api.contains("container_port = 3000"));
    assert!(
        api.contains("google_sql_database_instance.db,")
            || api.contains("google_sql_database_instance.db]")
    );
}

#[test]
fn self_reference_defines_project_data_source() {
    let result = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:80"]
    environment:
      SELF_ENDPOINT: http://api:80/self
"#,
        false,
    );
    no_errors(&result);
    assert!(result.files["compute.tf"].contains("data \"google_project\" \"dodeploy\""));
}

#[test]
fn mutual_service_calls_use_secure_cycle_free_addresses() {
    let result = generate(
        r#"
services:
  api_one:
    image: nginx
    expose: ["3000"]
    environment:
      ENDPOINTS: http://api_two:4000/a,https://api_two:4000/b
      SOCKET: ws://api_two:4000/socket
      CUSTOM: grpc://api_two:4000
      OTHER_PORT_ENDPOINT: http://api_two:5000
  api_two:
    image: nginx
    expose: ["4000"]
    environment:
      BACK: http://api_one:3000
  proxy:
    image: nginx
    ports: ["8080:80"]
    depends_on: [api_one]
"#,
        true,
    );
    no_errors(&result);
    let one = block(&result, "google_cloud_run_v2_service", "api-one");
    let two = block(&result, "google_cloud_run_v2_service", "api-two");
    assert_eq!(one.matches("https://api-two-").count(), 3, "{one}");
    assert!(one.contains("wss://api-two-"));
    assert!(one.contains("grpc://api_two:4000"));
    assert!(two.contains("https://api-one-"));
    assert!(!one.contains("google_cloud_run_v2_service.api-two"));
    assert!(!two.contains("google_cloud_run_v2_service.api-one"));
    assert!(result.files["compute.tf"].contains("Cloud Run service discovery supports HTTP"));
    assert!(result.files["compute.tf"].contains("the URL targets a different port"));
    assert!(result.files["network.tf"].contains("google_dns_managed_zone"));
    assert!(result.files["compute.tf"].contains("google_service_account.proxy.member"));
    assert_eq!(
        result.files["compute.tf"]
            .matches("resource \"google_cloud_run_v2_service_iam_member\"")
            .count(),
        3
    );
}

#[test]
fn long_names_are_bounded_and_collisions_fail() {
    let prefix = "a".repeat(55);
    let yaml = format!(
        r#"
services:
  {prefix}-one:
    image: nginx
    ports: ["8080:80"]
  {prefix}-two:
    image: nginx
    ports: ["8081:80"]
  {prefix}-cache-one: {{ image: redis:7 }}
  {prefix}-cache-two: {{ image: redis:7 }}
"#
    );
    let result = generate(&yaml, false);
    no_errors(&result);
    let mut names = Vec::new();
    for file in ["compute.tf", "data.tf"] {
        let mut kind = "";
        for line in result.files[file].lines() {
            if line.starts_with("resource ") {
                kind = line;
            } else if line.starts_with("  name ")
                && (kind.contains("\"google_cloud_run_v2_service\"")
                    || kind.contains("\"google_redis_instance\""))
            {
                let name = line.split('"').nth(1).unwrap().to_string();
                let limit = if kind.contains("google_redis_instance") {
                    40
                } else {
                    49
                };
                assert!(name.len() <= limit, "{name}");
                names.push(name);
            }
        }
    }
    assert_eq!(names.len(), 4);
    assert_eq!(names.iter().collect::<IndexSet<_>>().len(), 4);

    let shortened = runtime::bounded(&format!("{prefix}-one"), 49);
    let collision = format!(
        r#"
services:
  {prefix}-one:
    image: nginx
    ports: ["8080:80"]
  {shortened}:
    image: nginx
    ports: ["8081:80"]
"#
    );
    let result = generate(&collision, false);
    assert!(result.diagnostics.iter().any(|d| {
        d.severity == DiagnosticSeverity::Error && d.message.contains("both produce")
    }));
}

#[test]
fn invalid_database_identifiers_fail_generation() {
    let result = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:80"]
  db:
    image: postgres:16
    environment:
      POSTGRES_USER: pg_admin
      POSTGRES_DB: "bad database"
"#,
        false,
    );
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .map(|d| d.message.as_str())
        .collect();
    assert!(
        errors.iter().any(|e| e.contains("Cloud SQL username")),
        "{errors:?}"
    );
    assert!(
        errors.iter().any(|e| e.contains("Cloud SQL database name")),
        "{errors:?}"
    );
}

#[test]
fn production_adds_security_availability_and_remote_state() {
    let yaml = include_str!("../../../../tests/compose/fixtures/minishop.yaml");
    let production = generate(yaml, true);
    no_errors(&production);
    let db = block(&production, "google_sql_database_instance", "orders-db");
    for expected in [
        "availability_type = \"REGIONAL\"",
        "point_in_time_recovery_enabled = true",
        "retained_backups = 30",
        "ssl_mode        = \"ENCRYPTED_ONLY\"",
        "deletion_protection_enabled = true",
        "prevent_destroy = true",
        "ipv4_enabled    = false",
    ] {
        let normalize = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            normalize(db).contains(&normalize(expected)),
            "missing {expected}\n{db}"
        );
    }
    let redis = block(&production, "google_redis_instance", "redis");
    assert!(redis.contains("STANDARD_HA"));
    assert!(redis.contains("auth_enabled"));
    assert!(redis.contains("SERVER_AUTHENTICATION"));
    assert!(production.files["providers.tf"].contains("backend \"gcs\""));
    for service in ["proxy", "gateway", "orders", "inventory", "notifications"] {
        let service = block(&production, "google_cloud_run_v2_service", service);
        assert!(service.contains("min_instance_count = 2"));
        assert!(service.contains("deletion_protection = true"));
    }
    assert!(secrets(&production).iter().any(|s| s.contains("rediss://")));
    assert!(
        secrets(&production)
            .iter()
            .any(|s| s.contains("sslmode=require"))
    );
    assert!(production.files["variables.tf"].contains("length(var.db_password) >= 12"));
    assert!(!all(&production).contains("allUsers"));

    let balanced = generate(yaml, false);
    no_errors(&balanced);
    assert!(!balanced.files["providers.tf"].contains("backend "));
    let db = block(&balanced, "google_sql_database_instance", "orders-db");
    assert!(db.contains("ZONAL"));
    assert!(db.contains("backup_configuration"));
    assert!(!db.contains("prevent_destroy"));
    assert!(!block(&balanced, "google_redis_instance", "redis").contains("STANDARD_HA"));
}

#[test]
fn production_rejects_plaintext_database_url_options() {
    let result = generate(
        r#"
services:
  api:
    image: nginx
    ports: ["8080:80"]
    environment:
      DATABASE_URL: postgres://db/app?sslmode=disable
  db: { image: postgres:16 }
"#,
        true,
    );
    no_errors(&result);
    assert!(result.files["compute.tf"].contains("production database connections require TLS"));
    assert!(!all(&result).contains("sslmode=disable"));
}

#[test]
fn mysql_production_enables_binary_logging_and_bucket_protection() {
    let mut project = ir(
        r#"
services:
  web:
    image: nginx
    ports: ["8080:80"]
    environment:
      DATABASE_URL: mysql://db/shop
  db: { image: mysql:8.0 }
"#,
        true,
    );
    project.storage.push(StorageNode {
        name: "uploads".to_string(),
        kind: StorageKind::Uploads,
        source: crate::ir::Source::Compose,
        shared_by: Vec::new(),
        size_gb: None,
    });
    let result = render(&project);
    no_errors(&result);
    let db = block(&result, "google_sql_database_instance", "db");
    let normalized = db.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(normalized.contains("binary_log_enabled = true"), "{db}");
    let bucket = block(&result, "google_storage_bucket", "uploads");
    assert!(bucket.contains("public_access_prevention"));
    assert!(bucket.contains("versioning"));
    assert!(bucket.contains("prevent_destroy = true"));
}
