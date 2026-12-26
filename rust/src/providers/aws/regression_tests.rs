use super::*;
use crate::ir::{Meta, NetworkIR, Port, Source};

fn compose(source: &str) -> ProjectIR {
    crate::compose::normalize_source(source)
        .expect("valid compose")
        .ir
}

fn errors(result: &RenderResult) -> Vec<&str> {
    result
        .diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .map(|d| d.message.as_str())
        .collect()
}

fn has_warning(result: &RenderResult, text: &str) -> bool {
    result
        .diagnostics
        .iter()
        .any(|d| d.severity == DiagnosticSeverity::Warning && d.message.contains(text))
}

fn deferred(result: &RenderResult, text: &str) -> bool {
    result.files.values().any(|file| {
        file.lines()
            .any(|line| line.contains("TODO(dodeploy)") && line.contains(text))
    })
}

fn resource<'a>(text: &'a str, kind: &str, name: &str) -> &'a str {
    let start = format!("resource \"{kind}\" \"{name}\" {{");
    let index = text
        .find(&start)
        .unwrap_or_else(|| panic!("missing {start}\n{text}"));
    let rest = &text[index..];
    let end = rest.find("\n}").map(|end| end + 2).unwrap_or(rest.len());
    &rest[..end]
}

const MULTI: &str = r#"
name: my_shop
services:
  api:
    image: nginx:1.27
    environment:
      DATABASE_DSN: postgres://second:synthetic@second-db:5432/second
      REDIS_DSN: redis://second-cache:6379/2
  first-db:
    image: mysql:8.0
  second-db:
    image: postgres:16
    environment:
      POSTGRES_DB: second
  first-cache:
    image: redis:7
  second-cache:
    image: redis:7
"#;

#[test]
fn connections_follow_original_urls_and_dependencies() {
    let mut ir = compose(MULTI);
    let result = render(&ir);
    assert!(errors(&result).is_empty(), "{:?}", errors(&result));
    let db = resource(
        &result.files["compute.tf"],
        "aws_secretsmanager_secret_version",
        "secret_api_database_dsn",
    );
    assert!(db.contains("aws_db_instance.second-db.address"), "{db}");
    assert!(!db.contains("aws_db_instance.first-db"), "{db}");
    let redis = resource(
        &result.files["compute.tf"],
        "aws_secretsmanager_secret_version",
        "secret_api_redis_dsn",
    );
    assert!(
        redis.contains("aws_elasticache_replication_group.second-cache.primary_endpoint_address"),
        "{redis}"
    );
    assert!(redis.contains(":6379/2"), "{redis}");
    assert!(!result.files.values().any(|f| f.contains("synthetic@")));

    ir.compute[0].env.shift_remove("DATABASE_DSN");
    ir.compute[0]
        .env
        .insert("DATABASE_DSN_FILE".into(), "/run/secrets/database".into());
    ir.compute[0].secrets.retain(|key| key != "DATABASE_DSN");
    ir.compute[0].secrets.push("DATABASE_DSN_FILE".into());
    ir.compute[0].depends_on = vec!["second-db".into()];
    let result = render(&ir);
    assert!(
        resource(
            &result.files["compute.tf"],
            "aws_secretsmanager_secret_version",
            "secret_api_database_dsn"
        )
        .contains("aws_db_instance.second-db.address")
    );
}

#[test]
fn external_and_ambiguous_connections_require_user_secrets() {
    let mut ir = compose(MULTI);
    ir.compute[0].env.insert(
        "DATABASE_DSN".into(),
        "postgres://user:synthetic@db.example.com:5432/external".into(),
    );
    ir.compute[0].env.insert("REDIS_DSN".into(), String::new());
    ir.compute[0].depends_on.clear();
    let result = render(&ir);
    let compute = &result.files["compute.tf"];
    assert!(compute.contains("var.api_DATABASE_DSN"));
    assert!(compute.contains("var.api_REDIS_DSN"));
    assert!(!compute.contains("postgres://"));
    assert!(!compute.contains("rediss://"));
    assert!(deferred(
        &result,
        "\"DATABASE_DSN\" requires a user-supplied"
    ));
    assert!(deferred(&result, "\"REDIS_DSN\" requires a user-supplied"));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|d| !d.message.contains("synthetic"))
    );

    ir.compute[0].env.insert(
        "DATABASE_DSN".into(),
        "mysql://second-db:3306/second".into(),
    );
    let result = render(&ir);
    assert!(deferred(&result, "connection protocol does not match"));

    ir.compute[0].env.insert(
        "DATABASE_DSN".into(),
        "postgres://second-db:5432/another".into(),
    );
    let result = render(&ir);
    assert!(deferred(&result, "selects a different database"));
}

#[test]
fn published_images_and_digests_are_preserved() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let ir = compose(&format!(
        r#"
services:
  public:
    image: bitnami/nginx:1.27
  pinned:
    image: grafana/grafana@{digest}
  built:
    image: team/built:1.0@{digest}
    build: .
  marked:
    image: team/marked:local
  external:
    image: ghcr.io/acme/app@{digest}
    build: .
"#
    ));
    let result = render(&ir);
    let compute = &result.files["compute.tf"];
    assert!(compute.contains("\"bitnami/nginx:1.27\""));
    assert!(compute.contains(&format!("\"grafana/grafana@{digest}\"")));
    assert!(compute.contains(&format!(
        "${{aws_ecr_repository.built.repository_url}}:1.0@{digest}"
    )));
    assert!(compute.contains("${aws_ecr_repository.marked.repository_url}:local"));
    assert!(compute.contains(&format!("\"ghcr.io/acme/app@{digest}\"")));
    assert!(!compute.contains("resource \"aws_ecr_repository\" \"public\""));
    assert!(!compute.contains("resource \"aws_ecr_repository\" \"pinned\""));
    assert!(has_warning(&result, "\"built\": image"));
    assert!(!has_warning(&result, "\"public\": image"));

    let mut ec2 = ir.clone();
    ec2.compute[2].target = Some(ComputeTarget::Ec2);
    let result = render(&ec2);
    assert!(result.files["ec2.tf"].contains(&format!(
        "'${{aws_ecr_repository.built.repository_url}}:1.0@{digest}'"
    )));
}

#[test]
fn ec2_can_pull_private_images_and_reach_databases() {
    let mut ir = compose(
        r#"
services:
  api:
    build: .
    environment:
      DB_HOST: db
      DB_PORT: "5432"
  db:
    image: postgres:16
"#,
    );
    ir.compute[0].target = Some(ComputeTarget::Ec2);
    let result = render(&ir);
    assert!(errors(&result).is_empty(), "{:?}", errors(&result));
    let ec2 = &result.files["ec2.tf"];
    assert!(ec2.contains("aws_iam_instance_profile.ec2_ecr.name"));
    assert!(ec2.contains("aws_ecr_repository.api.arn"));
    assert!(ec2.contains("aws ecr get-login-password"));
    assert!(ec2.contains("docker login --username AWS --password-stdin"));
    assert!(ec2.contains("-e 'DB_HOST=${aws_db_instance.db.address}'"));
    assert!(ec2.contains("aws_db_instance.db"));
    assert!(result.files["network.tf"].contains("\"ec2_box|service_db|5432\""));
    assert!(!ec2.contains("AmazonEC2ContainerRegistryReadOnly"));
}

#[test]
fn invalid_database_identities_fail_generation() {
    let mut ir = compose(
        r#"
services:
  api:
    image: nginx
  db:
    image: postgres:16
    environment:
      POSTGRES_USER: customer_service_app
      POSTGRES_DB: shop-db
"#,
    );
    let result = render(&ir);
    let messages = errors(&result);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(messages[0].contains("POSTGRES_USER"));
    assert!(messages[1].contains("POSTGRES_DB"));

    ir.datastore_contracts[0].username = Some("customer_app".into());
    ir.datastore_contracts[0].database = Some("shop_db".into());
    assert!(errors(&render(&ir)).is_empty());

    ir.datastores[0].engine = DatastoreEngine::Mysql;
    ir.datastore_contracts[0].database = Some("a".repeat(65));
    assert!(errors(&render(&ir))[0].contains("MYSQL_DATABASE"));
    ir.datastore_contracts[0].database = Some("1shop".into());
    ir.datastore_contracts[0].username = Some("rdsadmin".into());
    assert_eq!(errors(&render(&ir)).len(), 2);
}

#[test]
fn colliding_secret_variables_remain_distinct() {
    let ir = compose(
        r#"
services:
  a-b:
    image: nginx
    environment:
      C_TOKEN: one
  a:
    image: nginx
    environment:
      b_C_TOKEN: two
  a_b_C:
    image: nginx
    environment:
      TOKEN_2: three
"#,
    );
    let result = render(&ir);
    let specs = secret_specs(&ir);
    let names: Vec<_> = specs
        .iter()
        .map(|spec| spec.var_name.clone().unwrap())
        .collect();
    assert_eq!(names, vec!["a_b_C_TOKEN", "a_b_C_TOKEN_3", "a_b_C_TOKEN_2"]);
    for name in &names {
        assert_eq!(
            result.files["variables.tf"]
                .matches(&format!("variable \"{name}\""))
                .count(),
            1
        );
    }
    assert!(has_warning(&result, "already used by another input"));
}

#[test]
fn conflicting_file_and_direct_secrets_are_rejected() {
    let mut ir = compose(
        r#"
services:
  api:
    image: nginx
    environment:
      API_TOKEN_FILE: /run/secrets/api_token
      API_TOKEN: synthetic
"#,
    );
    let result = render(&ir);
    assert!(
        errors(&result)
            .iter()
            .any(|message| message.contains("keep only one definition"))
    );
    assert_eq!(secret_specs(&ir).len(), 1);

    ir.compute[0].secrets.retain(|key| key != "API_TOKEN");
    assert_eq!(errors(&render(&ir)).len(), 1);
    let mut ir = compose(
        r#"
services:
  api:
    image: nginx
    environment:
      API_TOKEN: synthetic
"#,
    );
    ir.compute[0].secrets.push("API_TOKEN".into());
    let result = render(&ir);
    assert!(errors(&result).is_empty());
    assert_eq!(secret_specs(&ir).len(), 1);
}

#[test]
fn all_urls_and_host_port_pairs_use_registered_discovery_names() {
    let ir = compose(
        r#"
name: my_shop
services:
  gateway:
    image: nginx
    environment:
      UPSTREAMS: http://api_v2:3000,http://api_v2:3000/other,https://example.com/x
      API_HOST: api_v2
      API_PORT: "8080"
      DB_HOST: db
      DB_PORT: "15432"
      LEGACY_HOST: API_V2
      DB_USER: api_v2
  api_v2:
    image: nginx
    ports:
      - "8080:3000"
  db:
    image: postgres:16
"#,
    );
    let mut ir = ir;
    ir.network.service_discovery = true;
    let result = render(&ir);
    let compute = &result.files["compute.tf"];
    assert!(
        compute.contains(
            "http://api-v2.${local.dodeploy_project}.local:3000,http://api-v2.${local.dodeploy_project}.local:3000/other,https://example.com/x"
        ),
        "{compute}"
    );
    assert!(
        compute.contains(
            "{ name = \"API_HOST\", value = \"api-v2.${local.dodeploy_project}.local\" }"
        )
    );
    assert!(compute.contains("{ name = \"API_PORT\", value = \"3000\" }"));
    assert!(compute.contains("{ name = \"DB_HOST\", value = \"${aws_db_instance.db.address}\" }"));
    assert!(compute.contains("{ name = \"DB_PORT\", value = \"5432\" }"));
    let discovery = resource(
        &result.files["network.tf"],
        "aws_service_discovery_service",
        "api-v2",
    );
    assert!(discovery.contains("\"api-v2\""));
    assert!(result.files["network.tf"].contains("\"service_gateway|service_db|5432\""));
    assert!(result.files["network.tf"].contains("\"service_gateway|service_api-v2|3000\""));
    assert!(has_warning(&result, "\"LEGACY_HOST\" still refers to"));
    assert!(!has_warning(&result, "\"DB_USER\" still refers to"));
    assert!(!has_warning(&result, "\"UPSTREAMS\" still refers to"));
}

#[test]
fn services_wait_for_datastores_and_secret_versions() {
    let ir = compose(
        r#"
services:
  api:
    image: nginx
    depends_on: [db, mongo]
    environment:
      API_TOKEN: synthetic
  db:
    image: postgres:16
  mongo:
    image: mongo:7
"#,
    );
    let result = render(&ir);
    let service = resource(&result.files["compute.tf"], "aws_ecs_service", "api");
    for dependency in [
        "aws_db_instance.db",
        "aws_docdb_cluster.mongo",
        "aws_docdb_cluster_instance.mongo",
        "aws_secretsmanager_secret_version.secret_api_api_token",
        "aws_security_group_rule.ingress",
    ] {
        assert!(service.contains(dependency), "{dependency}: {service}");
    }
}

#[test]
fn production_encrypts_databases_and_requires_secure_redundant_services() {
    let mut ir = compose(include_str!(
        "../../../../tests/compose/fixtures/minishop.yaml"
    ));
    ir.meta.budget = Budget::Production;
    ir.datastores.push(Datastore {
        name: "mongo".into(),
        engine: DatastoreEngine::Mongodb,
        version: None,
        detected: true,
    });
    let result = render(&ir);
    assert!(errors(&result).is_empty(), "{:?}", errors(&result));
    let data = &result.files["data.tf"];
    let rds = resource(data, "aws_db_instance", "orders-db");
    let doc = resource(data, "aws_docdb_cluster", "mongo");
    for block in [rds, doc] {
        for (key, value) in [
            ("storage_encrypted", "true"),
            ("backup_retention_period", "30"),
            ("deletion_protection", "true"),
            ("skip_final_snapshot", "false"),
        ] {
            assert!(
                block.lines().any(|line| {
                    line.split_once('=')
                        .is_some_and(|(k, v)| k.trim() == key && v.trim() == value)
                }),
                "{key}: {block}"
            );
        }
    }
    assert!(doc.contains("final_snapshot_identifier"));

    let variables = &result.files["variables.tf"];
    let certificate = variables
        .split("variable \"certificate_arn\" {")
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert!(!certificate.contains("default"));
    assert!(certificate.contains("nullable    = false"));
    assert!(variables.contains("Production requires alarm_email"));
    assert!(variables.contains("default     = \"prod\""));
    assert!(variables.contains("printable ASCII"));

    let compute = &result.files["compute.tf"];
    assert_eq!(compute.matches("desired_count   = 2").count(), 5);
    assert!(compute.contains("retention_in_days = 30"));
    assert!(result.files["network.tf"].contains("resource \"aws_nat_gateway\" \"secondary\""));
    assert!(result.files["providers.tf"].contains("encrypt = true"));
    assert!(result.files["outputs.tf"].contains("output \"ecr_proxy_repository_url\""));
    assert!(deferred(&result, "create aws_ecr_repository.proxy first"));
    assert!(deferred(&result, "initialize the schema"));
    assert!(deferred(&result, "file secret"));

    ir.meta.budget = Budget::Balanced;
    let result = render(&ir);
    assert!(!result.files["compute.tf"].contains("aws_cloudwatch_metric_alarm"));
    assert!(!result.files["compute.tf"].contains("aws_sns_topic"));
    assert!(result.files["compute.tf"].contains("retention_in_days = 14"));
    assert!(result.files["compute.tf"].contains("desired_count   = 1"));
    assert!(!result.files["network.tf"].contains("resource \"aws_nat_gateway\" \"secondary\""));
}

#[test]
fn production_rejects_direct_public_ec2_ports() {
    let mut ir = compose(
        r#"
services:
  web:
    image: nginx
    ports: ["80:80"]
"#,
    );
    ir.compute[0].target = Some(ComputeTarget::Ec2);
    ir.meta.budget = Budget::Production;
    assert!(
        errors(&render(&ir))
            .iter()
            .any(|e| e.contains("production EC2 deployment"))
    );
    ir.compute[0].ports = vec![Port {
        container: 80,
        host: None,
        protocol: Protocol::Tcp,
        public: false,
    }];
    let result = render(&ir);
    assert!(errors(&result).is_empty());
    assert!(deferred(
        &result,
        "production EC2 runs on a single instance"
    ));
}

#[test]
fn database_credentials_are_separate_and_validated() {
    let ir = compose(MULTI);
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(resource(data, "aws_db_instance", "first-db").contains("var.first_db_admin_password"));
    assert!(
        resource(data, "aws_db_instance", "second-db").contains("var.second_db_admin_password")
    );
    assert!(
        resource(data, "aws_elasticache_replication_group", "second-cache")
            .contains("var.second_cache_redis_password")
    );
    let compute = &result.files["compute.tf"];
    assert!(
        compute.contains(
            "postgres://dodeploy_app:${urlencode(random_password.app_second-db.result)}@"
        )
    );
    assert!(!compute.contains("${urlencode(var.db_password)}"));
    assert!(deferred(
        &result,
        "create restricted database user dodeploy_app"
    ));

    let variables = &result.files["variables.tf"];
    assert!(variables.contains("first_db_admin_password must contain 8-41"));
    assert!(variables.contains("second_db_admin_password must contain 8-128"));
    assert!(data.contains("Each datastore must use a distinct password"));
}

#[test]
fn project_name_controls_resource_and_discovery_names() {
    let mut ir = compose(MULTI);
    ir.network.service_discovery = true;
    let result = render(&ir);
    let providers = &result.files["providers.tf"];
    assert!(providers.contains("var.project_name == \"my_shop\" ? \"my-shop\""));
    assert!(providers.contains("dodeploy_project_prefix"));
    assert!(result.files["data.tf"].contains("${local.dodeploy_project_prefix["));
    assert!(result.files["network.tf"].contains("\"${local.dodeploy_project}.local\""));

    let empty = ProjectIR {
        meta: Meta::new("empty", Source::Compose),
        compute: vec![],
        datastores: vec![],
        storage: vec![],
        network: NetworkIR::default(),
        datastore_contracts: vec![],
        external_services: Vec::new(),
    };
    assert!(errors(&render(&empty)).is_empty());
}

#[test]
fn security_group_rule_addresses_survive_insertion() {
    let mut ir = compose(
        r#"
services:
  api:
    image: nginx
    depends_on: [db]
  worker:
    image: nginx
  db:
    image: postgres:16
  cache:
    image: redis:7
"#,
    );
    let before = render(&ir).files["network.tf"].clone();
    assert!(before.contains("\"service_api|service_db|5432\""));
    assert!(before.contains("from = aws_security_group_rule.ingress_0"));
    assert!(
        before.contains("to   = aws_security_group_rule.ingress[\"service_api|service_db|5432\"]")
    );

    ir.network.security_group_rules.insert(
        0,
        crate::ir::SecurityGroupRule {
            from: "worker".into(),
            to: "cache".into(),
            port: 6379,
        },
    );
    let after = render(&ir).files["network.tf"].clone();
    let line = |text: &str| {
        text.lines()
            .find(|line| line.contains("\"service_api|service_db|5432\" "))
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(line(&before), line(&after));
    assert!(after.contains("\"service_worker|service_cache|6379\""));
}

#[test]
fn production_app_runner_keeps_two_instances() {
    let mut ir = compose(
        r#"
services:
  web:
    image: public.ecr.aws/nginx/nginx:1.27
    ports: ["80:80"]
"#,
    );
    ir.compute[0].target = Some(ComputeTarget::Apprunner);
    let balanced = render(&ir);
    assert!(!balanced.files["apprunner.tf"].contains("auto_scaling_configuration"));
    ir.meta.budget = Budget::Production;
    let production = render(&ir);
    let text = &production.files["apprunner.tf"];
    assert!(text.contains("aws_apprunner_auto_scaling_configuration_version.main.arn"));
    assert!(
        text.contains("min_size                        = 2")
            || text.lines().any(|line| {
                line.split_once('=')
                    .is_some_and(|(key, value)| key.trim() == "min_size" && value.trim() == "2")
            })
    );
}
