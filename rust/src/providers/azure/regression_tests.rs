use super::*;

fn render_compose(yaml: &str, budget: Budget) -> RenderResult {
    let mut ir = crate::compose::normalize_source(yaml)
        .expect("valid compose")
        .ir;
    ir.meta.budget = budget;
    ir.meta.provider = ProviderId::Azure;
    render(&ir)
}

fn file<'a>(result: &'a RenderResult, name: &str) -> &'a str {
    result.files.get(name).map(String::as_str).unwrap_or("")
}

fn app<'a>(result: &'a RenderResult, name: &str) -> &'a str {
    let compute = file(result, "compute.tf");
    let marker = format!("resource \"azurerm_container_app\" \"{name}\"");
    let start = compute
        .find(&marker)
        .unwrap_or_else(|| panic!("missing {marker}\n{compute}"));
    let rest = &compute[start..];
    let end = rest[marker.len()..]
        .find("\nresource \"")
        .map(|i| i + marker.len())
        .unwrap_or(rest.len());
    &rest[..end]
}

fn todos(result: &RenderResult) -> Vec<&str> {
    result
        .files
        .values()
        .flat_map(|content| content.lines())
        .filter(|line| line.contains("TODO(dodeploy)"))
        .collect()
}

#[test]
fn bidirectional_services_use_environment_domain() {
    let result = render_compose(
        r#"
services:
  api_v1:
    image: nginx:1.27
    ports: ["3000:3000"]
    environment:
      PEER: http://api_v2:3001/path
  api_v2:
    image: nginx:1.27
    expose: ["3001"]
    environment:
      PEER: https://api_v1:3000
"#,
        Budget::Balanced,
    );
    let first = app(&result, "api-v1");
    let second = app(&result, "api-v2");
    assert!(first.contains(
        "https://${local.container_app_prefix}-api-v2.internal.${azurerm_container_app_environment.main.default_domain}/path"
    ), "{first}");
    assert!(second.contains(
        "https://${local.container_app_prefix}-api-v1.${azurerm_container_app_environment.main.default_domain}"
    ), "{second}");
    assert!(!file(&result, "compute.tf").contains("azurerm_container_app.api-v"));
    assert!(todos(&result).is_empty(), "{:?}", todos(&result));
}

#[test]
fn preserves_websocket_and_reports_unsupported_protocols_and_ports() {
    let result = render_compose(
        r#"
services:
  client:
    image: nginx:1.27
    environment:
      SOCKET: ws://server:3000/socket
      SECURE_SOCKET: wss://server:3000/secure
      GRPC: grpc://server:3000
      TCP: tcp://server:3000
      OTHER_PORT: http://server:9000/admin
      LIST: http://server:3000/a,http://server:3000/b
  server:
    image: nginx:1.27
    expose: ["3000"]
"#,
        Budget::Balanced,
    );
    let client = app(&result, "client");
    assert!(client.contains("wss://${local.container_app_prefix}-server.internal."));
    assert_eq!(client.matches("\"wss://").count(), 2);
    assert!(client.contains("\"grpc://server:3000\""));
    assert!(client.contains("\"tcp://server:3000\""));
    let pending = todos(&result).join("\n");
    assert!(
        pending.contains("unsupported protocol \"grpc\""),
        "{pending}"
    );
    assert!(
        pending.contains("unsupported protocol \"tcp\""),
        "{pending}"
    );
    assert!(pending.contains("URL uses port 9000"), "{pending}");
    assert!(!pending.contains("\"SOCKET\""), "{pending}");
}

#[test]
fn separates_colliding_registry_images_and_preserves_unique_ones() {
    let result = render_compose(
        r#"
services:
  first:
    image: team/app:local
    build: ./first
  second:
    image: other/app:local
    build: ./second
  third:
    image: team/unique:local
    build: ./third
  fourth:
    image: team/pinned@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
    build: ./fourth
  first-copy:
    image: first:local
    build: ./copy
"#,
        Budget::Balanced,
    );
    let image = |name: &str| {
        app(&result, name)
            .lines()
            .find(|line| line.trim_start().starts_with("image"))
            .unwrap()
            .trim()
            .to_string()
    };
    let images: Vec<String> = ["first", "second", "third", "fourth", "first-copy"]
        .iter()
        .map(|name| image(name))
        .collect();
    let unique: IndexSet<_> = images.iter().collect();
    assert_eq!(unique.len(), images.len(), "{images:?}");
    assert!(images[0].contains("/first-"), "{images:?}");
    assert!(images[4].contains("/first:local"), "{images:?}");
    assert!(images[1].contains("/second:local"), "{images:?}");
    assert!(images[2].contains("/unique:local"), "{images:?}");
    assert!(images[3].contains(
        "/pinned@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    ));
    assert!(file(&result, "outputs.tf").contains("container_registry_images"));
}

#[test]
fn long_names_are_unique_and_final_collisions_fail() {
    let yaml = r#"
services:
  notifications-service-primary:
    image: nginx:1.27
  notifications-service-secondary:
    image: nginx:1.27
  short:
    image: nginx:1.27
  customer-orders-database-primary:
    image: postgres:16
  customer-orders-database-secondary:
    image: postgres:16
"#;
    let result = render_compose(yaml, Budget::Balanced);
    let a = bounded_cloud_name("notifications-service-primary", CONTAINER_APP_MAX_LABEL);
    let b = bounded_cloud_name("notifications-service-secondary", CONTAINER_APP_MAX_LABEL);
    assert_ne!(a, b);
    assert!(a.len() <= 21 && b.len() <= 21);
    assert!(app(&result, "short").contains("${local.container_app_prefix}-short"));
    let data = file(&result, "data.tf");
    for name in [
        "customer-orders-database-primary",
        "customer-orders-database-secondary",
    ] {
        assert!(data.contains(&bounded_cloud_name(name, CLOUD_LABEL_MAX)));
    }

    let mut ir = crate::compose::normalize_source(yaml).unwrap().ir;
    let mut collision = ir.compute[0].clone();
    collision.name = a.clone();
    ir.compute.push(collision);
    let result = render(&ir);
    assert!(result.diagnostics.iter().any(|d| {
        d.severity == DiagnosticSeverity::Error && d.message.contains("Container App names")
    }));
}

const MULTI_DB: &str = r#"
services:
  direct:
    image: nginx:1.27
    environment:
      DATABASE_DSN: postgres://second:topsecret@second-db:5432/second
      REDIS_DSN: redis://second-cache:6379/2
    depends_on: [first-db, first-cache]
  dependent:
    image: nginx:1.27
    environment:
      DATABASE_DSN_FILE: /run/secrets/database_dsn
      REDIS_DSN_FILE: /run/secrets/redis_dsn
    depends_on: [second-db, second-cache]
  external:
    image: nginx:1.27
    environment:
      DATABASE_DSN: postgres://user:external-secret@db.example.com:5432/app
      REDIS_DSN: redis://cache.example.com:6379/0
    depends_on: [first-db, first-cache]
  ambiguous:
    image: nginx:1.27
    environment:
      DATABASE_DSN_FILE: /run/secrets/database_dsn
      REDIS_DSN_FILE: /run/secrets/redis_dsn
  first-db:
    image: mysql:8.0
  second-db:
    image: postgres:16
    environment:
      POSTGRES_USER: second
      POSTGRES_DB: second
  first-cache:
    image: redis:7
  second-cache:
    image: redis:7
"#;

#[test]
fn resolves_connections_from_urls_and_dependencies() {
    let result = render_compose(MULTI_DB, Budget::Balanced);
    for name in ["direct", "dependent"] {
        let block = app(&result, name);
        assert!(
            block.contains("azurerm_postgresql_flexible_server.second-db.fqdn"),
            "{block}"
        );
        assert!(
            block.contains("azurerm_redis_cache.second-cache.hostname"),
            "{block}"
        );
        assert!(!block.contains("first-db.fqdn"));
        assert!(!block.contains("first-cache.hostname"));
    }
    assert!(app(&result, "direct").contains(":6380/2"));
    for name in ["external", "ambiguous"] {
        let block = app(&result, name);
        assert!(
            block.contains(&format!("var.{name}__database_dsn")),
            "{block}"
        );
        assert!(block.contains(&format!("var.{name}__redis_dsn")), "{block}");
        assert!(!block.contains(".fqdn"));
        assert!(file(&result, "variables.tf").contains(&format!("{name}__database_dsn")));
    }
    let all = result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    for secret in ["topsecret", "external-secret"] {
        assert!(!all.contains(secret));
        assert!(
            !result
                .diagnostics
                .iter()
                .any(|d| d.message.contains(secret))
        );
    }
    let pending = todos(&result).join("\n");
    assert!(pending.contains("\"external\" env \"DATABASE_DSN\""));
    assert!(pending.contains("\"ambiguous\" env \"REDIS_DSN_FILE\""));
    assert_eq!(
        todos(&result)
            .iter()
            .filter(|line| line.contains("translated from a file secret"))
            .count(),
        4
    );
}

#[test]
fn defers_mismatched_database_and_engine_connections() {
    for url in [
        "mysql://db:3306/app",
        "postgres://db:5432/other",
        "postgres://db:5432/app?host=external.example.com",
        "postgres://db:5432/app,postgres://other:5432/app",
    ] {
        let yaml = format!(
            r#"
services:
  api:
    image: nginx:1.27
    environment:
      DATABASE_DSN: "{url}"
  db:
    image: postgres:16
    environment:
      POSTGRES_DB: app
"#
        );
        let result = render_compose(&yaml, Budget::Balanced);
        assert!(
            app(&result, "api").contains("var.api__database_dsn"),
            "{url}\n{}",
            app(&result, "api")
        );
        assert!(!todos(&result).is_empty());
    }
}

#[test]
fn rewrites_conventional_host_and_port_variables() {
    let result = render_compose(
        r#"
services:
  api:
    image: nginx:1.27
    environment:
      DB_HOST: db
      DB_PORT: "5432"
      MYSQL_HOSTNAME: mysql
      MYSQL_PORT: "3306"
      REDIS_HOST: cache
      REDIS_PORT: "6379"
      BACKEND_HOST: backend
      BACKEND_PORT: "3000"
      EXTERNAL_HOST: db.example.com
      EXTERNAL_PORT: "1234"
      PORT: "8080"
      LEGACY_ENDPOINT: db:5432
  backend:
    image: nginx:1.27
    expose: ["3000"]
  db:
    image: postgres:16
  mysql:
    image: mysql:8.0
  cache:
    image: redis:7
"#,
        Budget::Production,
    );
    let block = app(&result, "api");
    let env = |key: &str| -> String {
        let marker = format!("\"{key}\"");
        block
            .split("env {")
            .find(|part| {
                part.lines().any(|line| {
                    line.trim_start().starts_with("name") && line.trim_end().ends_with(&marker)
                })
            })
            .unwrap_or_else(|| panic!("missing {key}: {block}"))
            .to_string()
    };
    assert!(env("DB_HOST").contains("azurerm_postgresql_flexible_server.db.fqdn"));
    assert!(env("DB_PORT").contains("\"5432\""));
    assert!(env("MYSQL_HOSTNAME").contains("azurerm_mysql_flexible_server.mysql.fqdn"));
    assert!(env("MYSQL_PORT").contains("\"3306\""));
    assert!(env("REDIS_HOST").contains("azurerm_redis_cache.cache.hostname"));
    assert!(env("REDIS_PORT").contains("\"6380\""));
    assert!(
        env("BACKEND_HOST")
            .contains(".internal.${azurerm_container_app_environment.main.default_domain}")
    );
    assert!(env("BACKEND_PORT").contains("\"443\""));
    assert!(env("EXTERNAL_HOST").contains("\"db.example.com\""));
    assert!(env("EXTERNAL_PORT").contains("\"1234\""));
    assert!(env("PORT").contains("\"8080\""));
    assert!(block.contains("azurerm_private_endpoint.cache-redis"));
    let pending = todos(&result).join("\n");
    assert!(
        env("LEGACY_ENDPOINT").contains("azurerm_postgresql_flexible_server.db.fqdn"),
        "{}",
        env("LEGACY_ENDPOINT")
    );
    assert!(env("LEGACY_ENDPOINT").contains(":5432"));
    assert!(!pending.contains("\"LEGACY_ENDPOINT\""), "{pending}");
    assert!(!pending.contains("\"DB_HOST\""), "{pending}");

    let result = render_compose(
        r#"
services:
  api:
    image: nginx:1.27
    environment:
      LEGACY_ENDPOINT: missing:5432
"#,
        Budget::Production,
    );
    let pending = todos(&result).join("\n");
    assert!(pending.contains("\"LEGACY_ENDPOINT\""), "{pending}");
}

#[test]
fn production_secures_and_redundantly_runs_services() {
    let yaml = r#"
services:
  web:
    image: team/web:local
    build: .
    ports: ["8080:80"]
    environment:
      DATABASE_DSN_FILE: /run/secrets/database_dsn
    depends_on: [db, cache]
  db:
    image: postgres:16
  reports:
    image: mysql:8.0
  cache:
    image: redis:7
"#;
    let result = render_compose(yaml, Budget::Production);
    let web = app(&result, "web");
    assert!(web.contains("min_replicas = 2"));
    assert!(web.contains("allow_insecure_connections = false"));
    assert!(web.contains("postgres://dodeploy_app:${urlencode(var.db_app_password)}@"));
    assert!(!web.contains("urlencode(var.db_password)"));

    let data = file(&result, "data.tf");
    assert!(data.contains("var.reports_admin_password"));
    let mysql = data
        .split("resource \"azurerm_mysql_flexible_server\" \"reports\"")
        .nth(1)
        .unwrap()
        .split("\nresource \"")
        .next()
        .unwrap();
    assert!(mysql.contains("delegated_subnet_id"));
    assert!(!mysql.contains("public_network_access_enabled"));
    assert!(data.contains("var.reports_app_password"));
    assert!(data.contains("resource \"azurerm_private_endpoint\" \"cache-redis\""));
    assert!(data.contains("subresource_names"));
    assert!(data.contains("terraform_data"));
    let redis = data
        .split("resource \"azurerm_redis_cache\" \"cache\"")
        .nth(1)
        .unwrap()
        .split("\nresource \"")
        .next()
        .unwrap();
    assert!(redis.contains("public_network_access_enabled = false"));
    assert!(redis.contains("prevent_destroy = true"));

    let network = file(&result, "network.tf");
    assert!(network.contains("Microsoft.App/environments"));
    assert!(network.contains("workload_profile_type = \"Consumption\""));
    assert!(network.contains("zone_redundancy_enabled"));
    assert!(network.contains("privatelink.redis.cache.windows.net"));
    assert!(network.contains("cidrsubnet(var.vpc_cidr, 8, 4)"));

    let variables = file(&result, "variables.tf");
    let environment = variables
        .split("variable \"environment\"")
        .nth(1)
        .unwrap()
        .split("\nvariable ")
        .next()
        .unwrap();
    assert!(environment.contains("default = \"prod\""));
    for name in [
        "db_password",
        "db_app_password",
        "reports_admin_password",
        "reports_app_password",
    ] {
        let declaration = variables
            .split(&format!("variable \"{name}\""))
            .nth(1)
            .unwrap_or_else(|| panic!("missing {name}"))
            .split("\nvariable ")
            .next()
            .unwrap();
        assert!(declaration.contains("validation {"), "{declaration}");
    }
    let providers = file(&result, "providers.tf");
    assert!(providers.contains("use_azuread_auth = true"));
    let pending = todos(&result).join("\n");
    assert!(pending.contains("build and push image"));
    assert!(pending.contains("create restricted application user"));
    assert!(pending.contains("remote state backend"));

    let balanced = render_compose(yaml, Budget::Balanced);
    assert!(!app(&balanced, "web").contains("min_replicas = 2"));
    assert!(!file(&balanced, "data.tf").contains("azurerm_private_endpoint"));
    assert!(app(&balanced, "web").contains("urlencode(var.db_admin_password)"));
    assert!(file(&balanced, "variables.tf").contains("default = \"dev\""));
}

#[test]
fn projects_without_databases_do_not_validate_unused_database_password() {
    let result = render_compose(
        "services:\n  web:\n    image: nginx:1.27\n",
        Budget::Balanced,
    );
    let variables = file(&result, "variables.tf");
    let db = variables
        .split("variable \"db_password\"")
        .nth(1)
        .unwrap()
        .split("\nvariable ")
        .next()
        .unwrap();
    assert!(!db.contains("validation"));
}
