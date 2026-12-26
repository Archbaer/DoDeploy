use super::*;
use crate::ir::{
    Budget, ComputeUnit, Datastore, DatastoreContract, Healthcheck, Meta, NetworkIR, Port,
    SecurityGroupRule, Source, StorageNode,
};

fn expand_default_names(text: &str, project: &str) -> String {
    let project = tf_name(project);
    let marker = r#"${local.dodeploy_project_prefix[""#;
    let closing = r#""]}"#;
    let mut out = String::new();
    let mut rest = text;
    while let Some(index) = rest.find(marker) {
        out.push_str(&rest[..index]);
        rest = &rest[index + marker.len()..];
        let end = rest.find(closing).expect("closing prefix expression");
        let limit: usize = rest[..end].parse().expect("prefix length");
        out.push_str(&truncate_label(&project, limit));
        rest = &rest[end + closing.len()..];
    }
    out.push_str(rest);
    out.replace("${local.dodeploy_project}", &project)
}

/// Existing tests verify the names produced by the default project_name.
fn render(ir: &ProjectIR) -> RenderResult {
    let mut result = super::render(ir);
    for content in result.files.values_mut() {
        *content = expand_default_names(content, &ir.meta.name);
    }
    result
}

fn attr_matches(text: &str, key: &str, fragment: &str) -> bool {
    text.lines().any(|line| {
        let Some((name, value)) = line.split_once('=') else {
            return false;
        };
        name.trim() == key && value.contains(fragment)
    })
}

fn unit(name: &str, kind: ComputeKind) -> ComputeUnit {
    ComputeUnit {
        name: name.to_string(),
        source: Source::Compose,
        kind,
        target: None,
        image: Some("nginx:1.27-alpine".to_string()),
        build_context: None,
        ports: Vec::new(),
        cpu: None,
        memory_mb: None,
        env: IndexMap::new(),
        secrets: Vec::new(),
        command: None,
        entrypoint: None,
        healthcheck: None,
        depends_on: Vec::new(),
        execution: None,
        secret_mounts: Vec::new(),
    }
}

fn port(container: u16, host: Option<u16>, public: bool) -> Port {
    Port {
        container,
        host,
        protocol: Protocol::Tcp,
        public,
    }
}

fn project(name: &str, compute: Vec<ComputeUnit>) -> ProjectIR {
    let network = NetworkIR::derive(&compute, &[], &[]);
    ProjectIR {
        meta: Meta::new(name, Source::Compose),
        compute,
        datastores: Vec::new(),
        storage: Vec::new(),
        network,
        datastore_contracts: Vec::new(),
        external_services: Vec::new(),
    }
}

fn single_web_ir() -> ProjectIR {
    let mut web = unit("web", ComputeKind::Web);
    web.ports = vec![port(80, Some(8080), true)];
    project("l1-web", vec![web])
}

#[test]
fn recommendations_match_rule_order_and_filters() {
    let mut web = unit("web", ComputeKind::Web);
    web.secrets = vec!["TOKEN".to_string()];
    let mut jobs = unit("jobs", ComputeKind::Worker);
    jobs.build_context = Some("./jobs".to_string());
    let mut boxed = unit("box", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    let mut runner = unit("runner", ComputeKind::Web);
    runner.target = Some(ComputeTarget::Apprunner);
    let legacy = unit("legacy", ComputeKind::Stateful);
    let mut ir = project("recs", vec![web, jobs, boxed, runner, legacy]);
    ir.datastores = vec![
        Datastore {
            name: "pg".to_string(),
            engine: DatastoreEngine::Postgres,
            version: Some("16".to_string()),
            detected: true,
        },
        Datastore {
            name: "my".to_string(),
            engine: DatastoreEngine::Mysql,
            version: None,
            detected: true,
        },
        Datastore {
            name: "rd".to_string(),
            engine: DatastoreEngine::Redis,
            version: None,
            detected: true,
        },
        Datastore {
            name: "mg".to_string(),
            engine: DatastoreEngine::Mongodb,
            version: None,
            detected: true,
        },
    ];
    ir.storage = vec![
        StorageNode {
            name: "shared".to_string(),
            kind: StorageKind::SharedVolume,
            source: Source::Compose,
            shared_by: vec!["web".to_string()],
            size_gb: None,
        },
        StorageNode {
            name: "assets".to_string(),
            kind: StorageKind::StaticAssets,
            source: Source::Compose,
            shared_by: Vec::new(),
            size_gb: None,
        },
    ];
    ir.network.service_discovery = true;

    let recs = recommendations(&ir);
    let ids: Vec<&str> = recs.iter().map(|rec| rec.rule_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "aws.compute.web-fargate",
            "aws.compute.worker-fargate",
            "aws.compute.ec2-box",
            "aws.compute.app-runner",
            "aws.compute.stateful-ec2",
            "aws.datastore.postgres-rds",
            "aws.datastore.mysql-rds",
            "aws.datastore.redis-elasticache",
            "aws.datastore.mongodb-documentdb",
            "aws.storage.shared-volume-efs",
            "aws.storage.static-s3",
            "aws.network.service-discovery-cloudmap",
            "aws.secrets.secrets-manager",
            "aws.build.ecr",
        ]
    );
    assert_eq!(recs[0].severity, RecommendationSeverity::Suggestion);
    assert_eq!(recs[0].cost_tier, Some(CostTier::Medium));
    assert_eq!(
        recs[0].message,
        "Service \"web\": run on ECS Fargate behind an Application Load Balancer"
    );
    assert_eq!(
        recs[10].message,
        "Storage \"assets\": Amazon S3 + CloudFront"
    );

    let mut gap = unit("api", ComputeKind::Web);
    gap.env
        .insert("DB".to_string(), "postgres://db/app".to_string());
    gap.secrets = vec!["DATABASE_URL".to_string()];
    let recs = recommendations(&project("gap", vec![gap]));
    let gap_rec = recs
        .iter()
        .find(|rec| rec.rule_id == "aws.gap.missing-database")
        .unwrap();
    assert_eq!(gap_rec.severity, RecommendationSeverity::Warning);
    assert!(
        gap_rec
            .rationale
            .contains("DATABASE_URL, postgres://db/app")
    );
}

#[test]
fn render_single_web_emits_expected_files_and_sections() {
    let result = render(&single_web_ir());
    let keys: Vec<&str> = result.files.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        vec![
            "providers.tf",
            "variables.tf",
            "network.tf",
            "compute.tf",
            "data.tf",
            "outputs.tf"
        ]
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].severity, DiagnosticSeverity::Warning);
    assert!(result.diagnostics[0].message.contains("certificate_arn"));
    assert!(result.diagnostics[0].message.contains("WAF"));
    assert!(result.files["providers.tf"].contains("version = \"~> 5.0\""));
    assert!(result.files["providers.tf"].contains("hashicorp/random"));
    assert!(result.files["variables.tf"].contains("default = \"l1-web\""));
    assert!(result.files["variables.tf"].contains("variable \"environment\""));
    assert!(result.files["variables.tf"].contains("variable \"certificate_arn\""));
    assert!(result.files["network.tf"].contains("resource \"aws_lb_listener\" \"web_8080\""));
    assert!(
        result.files["network.tf"].contains("resource \"aws_security_group_rule\" \"ingress\"")
    );
    assert!(result.files["compute.tf"].contains("resource \"aws_ecs_service\" \"web\""));
    assert!(
        result.files["compute.tf"]
            .contains("portMappings = [{ containerPort = 80, protocol = \"tcp\" }]")
    );
    assert!(result.files["compute.tf"].contains("deployment_circuit_breaker"));
    assert_eq!(
        result.files["outputs.tf"],
        format!("{HEADER}output \"alb_dns_name\" {{\n  value = aws_lb.main.dns_name\n}}")
    );
}

#[test]
fn render_reports_duplicate_labels_and_stateful_sections() {
    let mut first = unit("web app", ComputeKind::Stateful);
    first.image = Some("img:1".to_string());
    let mut second = unit("web-app", ComputeKind::Web);
    second.ports = vec![port(80, Some(80), true)];
    let result = render(&project("dup", vec![first, second]));
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].severity, DiagnosticSeverity::Error);
    assert_eq!(result.diagnostics[0].stage, DiagnosticStage::Render);
    assert!(
        result.diagnostics[0]
            .message
            .contains("both sanitize to Terraform label")
    );
    assert!(result.files["compute.tf"].contains("# TODO(dodeploy): service names"));
    assert!(!result.files["compute.tf"].contains("aws_ecs_cluster"));

    let stateful = unit("legacy", ComputeKind::Stateful);
    let result = render(&project("state", vec![stateful]));
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].severity, DiagnosticSeverity::Warning);
    assert_eq!(
        result.diagnostics[0].message,
        "stateful service \"legacy\": no deployment was generated; deploy it on an EC2 instance with persistent EBS or EFS storage or use a managed service, configure backups, and update dependent services to use its endpoint"
    );
    assert!(
        result.files["compute.tf"]
            .contains("# TODO(dodeploy): stateful service \"legacy\": no deployment was generated")
    );
}

#[test]
fn render_targets_ec2_and_apprunner_with_diagnostics() {
    let mut api = unit("api", ComputeKind::Worker);
    api.cpu = Some(1.0);
    api.memory_mb = Some(512);
    let mut runner = unit("web", ComputeKind::Web);
    runner.target = Some(ComputeTarget::Apprunner);
    runner.image = Some("public.ecr.aws/x/web:v1".to_string());
    runner.ports = vec![port(8080, Some(8080), true)];
    runner.command = Some(vec![
        "nginx".to_string(),
        "-g".to_string(),
        "daemon off;".to_string(),
    ]);
    runner.entrypoint = Some(vec!["/custom-entry.sh".to_string()]);
    let mut boxed = unit("box app", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    boxed.image = Some("nginx; printf probe".to_string());
    boxed.entrypoint = Some(vec!["/bin/sh".to_string()]);
    boxed.command = Some(vec!["-c".to_string(), "sleep infinity".to_string()]);
    boxed.env.insert("QUOTE".to_string(), "it's".to_string());
    boxed.ports = vec![port(80, Some(80), true)];
    let result = render(&project("x", vec![api, runner, boxed]));

    let keys: Vec<&str> = result.files.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        vec![
            "providers.tf",
            "variables.tf",
            "network.tf",
            "compute.tf",
            "data.tf",
            "outputs.tf",
            "ec2.tf",
            "apprunner.tf"
        ]
    );
    let all = result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(all.matches("data \"aws_partition\" \"current\"").count(), 1);
    assert!(result.files["apprunner.tf"].contains("image_repository_type = \"ECR_PUBLIC\""));
    assert!(result.files["apprunner.tf"].contains("start_command = \"nginx -g daemon off;\""));
    assert!(result.files["ec2.tf"].contains("--entrypoint '/bin/sh'"));
    assert!(result.files["ec2.tf"].contains("-e 'QUOTE=it'\\''s'"));
    assert!(result.files["ec2.tf"].contains("'nginx; printf probe'"));
    assert!(result.files["ec2.tf"].contains("'sleep infinity'"));
    assert!(result.files["outputs.tf"].contains("apprunner_web_url"));
    assert!(result.files["outputs.tf"].contains("box_public_ip"));
    let messages: Vec<&str> = result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(
        messages,
        vec![
            "\"api\": requested task size is not a supported Fargate combination — snapped memory 512MiB → 2048MiB",
            "\"web\": entrypoint is not supported by App Runner and was dropped; bake it into the image or use command (rendered as start_command) instead",
            "ec2 box is a single point of failure (no HA) — cheapest option",
        ]
    );
}

fn has_unescaped_marker(text: &str, marker: &str, escape_char: char) -> bool {
    text.match_indices(marker).any(|(index, _)| {
        !text[..index]
            .chars()
            .next_back()
            .is_some_and(|ch| ch == escape_char)
    })
}

#[test]
fn ec2_user_data_escapes_hcl_template_markers() {
    let mut boxed = unit("box", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    boxed.image = Some("img:${TAG}".to_string());
    boxed.entrypoint = Some(vec!["/bin/${SHELL}".to_string(), "${ARG}".to_string()]);
    boxed.command = Some(vec![
        "sh".to_string(),
        "-c".to_string(),
        "echo ${HOME} %{ if x }y%{ endif }".to_string(),
    ]);
    boxed
        .env
        .insert("TEMPLATE".to_string(), "${var.db_password}".to_string());
    boxed.env.insert(
        "DIRECTIVE".to_string(),
        "%{ if true }changed%{ endif }".to_string(),
    );
    let result = render(&project("tpl", vec![boxed]));
    let ec2 = &result.files["ec2.tf"];
    assert!(ec2.contains("-e 'TEMPLATE=$${var.db_password}'"));
    assert!(ec2.contains("-e 'DIRECTIVE=%%{ if true }changed%%{ endif }'"));
    assert!(ec2.contains("'img:$${TAG}'"));
    assert!(ec2.contains("--entrypoint '/bin/$${SHELL}'"));
    assert!(ec2.contains("'$${ARG}'"));
    assert!(ec2.contains("'echo $${HOME} %%{ if x }y%%{ endif }'"));
    assert!(!has_unescaped_marker(
        &ec2.replace("${var.environment}", ""),
        "${",
        '$'
    ));
    assert!(!has_unescaped_marker(ec2, "%{", '%'));

    let mut builder = unit("builder", ComputeKind::Web);
    builder.target = Some(ComputeTarget::Ec2);
    builder.image = None;
    let result = render(&project("tpl", vec![builder]));
    assert!(
        result.files["ec2.tf"].contains("'${aws_ecr_repository.builder.repository_url}:latest'")
    );
    assert!(!result.files["ec2.tf"].contains("var.builder_image"));
    assert!(!result.files["variables.tf"].contains("variable \"builder_image\""));
}

#[test]
fn ec2_secret_todo_escapes_keys_without_line_break_injection() {
    let mut boxed = unit("box", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    boxed.secrets = vec![
        "API_TOKEN".to_string(),
        "BAD\nrm -rf / #".to_string(),
        "EVIL${var.x}%{y}\"q".to_string(),
    ];
    let result = render(&project("sec", vec![boxed]));
    let ec2 = &result.files["ec2.tf"];
    assert!(ec2.contains("aws_secretsmanager_secret.secret_box_api_token.arn"));
    assert!(ec2.contains("-e 'API_TOKEN'"));
    assert!(!ec2.contains("secret \"API_TOKEN\": value intentionally omitted"));
    assert!(ec2.contains("secret \"BAD\\nrm -rf / #\":"));
    assert!(ec2.contains("-e \"BAD\\nrm -rf / #\""));
    assert!(ec2.contains("secret \"EVIL$${var.x}%%{y}\\\"q\":"));
    assert!(ec2.lines().all(|line| !line.starts_with("rm -rf")));
    for line in ec2
        .lines()
        .filter(|line| line.starts_with("# TODO(dodeploy):"))
    {
        assert!(!has_unescaped_marker(line, "${", '$'));
        assert!(!has_unescaped_marker(line, "%{", '%'));
    }
}

#[test]
fn ec2_publishes_only_public_ports_without_host_collisions() {
    let mut api = unit("api", ComputeKind::Web);
    api.target = Some(ComputeTarget::Ec2);
    api.ports = vec![
        port(80, Some(8080), true),
        port(5432, Some(5432), false),
        port(3000, Some(3000), true),
    ];
    let mut worker = unit("worker", ComputeKind::Worker);
    worker.target = Some(ComputeTarget::Ec2);
    worker.ports = vec![port(81, Some(8080), true), port(9000, None, true)];
    let result = render(&project("ports", vec![api, worker]));
    let ec2 = &result.files["ec2.tf"];
    assert!(!ec2.contains("5432"));
    let api_line = ec2
        .lines()
        .find(|line| line.contains("--name api"))
        .unwrap();
    assert!(api_line.contains("-p 8080:80"));
    assert!(api_line.contains("-p 3000:3000"));
    let worker_line = ec2
        .lines()
        .find(|line| line.contains("--name worker"))
        .unwrap();
    assert!(!worker_line.contains("-p 8080:81"));
    assert!(worker_line.contains("-p 9000:9000"));
}

#[test]
fn apprunner_quotes_env_keys_and_selects_public_tcp_port() {
    let mut runner = unit("web", ComputeKind::Web);
    runner.target = Some(ComputeTarget::Apprunner);
    runner.image = Some("public.ecr.aws/x/web:v1".to_string());
    runner.ports = vec![
        Port {
            container: 9000,
            host: None,
            protocol: Protocol::Udp,
            public: true,
        },
        port(8080, Some(8080), true),
        port(7000, Some(7000), false),
    ];
    let hostile_key = "BAD KEY; ${x}\"q\nNEXT".to_string();
    runner.env.insert("FOO".to_string(), "bar".to_string());
    runner.env.insert(hostile_key.clone(), "v".to_string());
    let result = render(&project("app", vec![runner]));
    let app = &result.files["apprunner.tf"];
    assert!(
        app.lines()
            .any(|line| line.trim_start().starts_with("port") && line.contains("= \"8080\""))
    );
    assert!(app.contains("\"FOO\" = \"bar\""));
    assert!(app.contains(&format!("{} = {}", quote(&hostile_key), quote("v"))));

    let mut udp = unit("udp", ComputeKind::Web);
    udp.target = Some(ComputeTarget::Apprunner);
    udp.image = Some("x/y".to_string());
    udp.ports = vec![Port {
        container: 5353,
        host: Some(5353),
        protocol: Protocol::Udp,
        public: true,
    }];
    let result = render(&project("app", vec![udp]));
    assert!(
        result.files["apprunner.tf"]
            .lines()
            .any(|line| { line.trim_start().starts_with("port") && line.contains("= \"5353\"") })
    );

    let mut empty = unit("empty", ComputeKind::Web);
    empty.target = Some(ComputeTarget::Apprunner);
    empty.image = Some("x/y".to_string());
    let result = render(&project("app", vec![empty]));
    assert!(
        result.files["apprunner.tf"]
            .lines()
            .any(|line| { line.trim_start().starts_with("port") && line.contains("= \"8080\"") })
    );
}

#[test]
fn fargate_quarter_vcpu_keeps_512_mib_without_adjustment() {
    let mut api = unit("api", ComputeKind::Web);
    api.cpu = Some(0.25);
    api.memory_mb = Some(512);
    let size = fargate_size(&api);
    assert_eq!(size.cpu, 256);
    assert_eq!(size.memory, 512);
    assert!(size.adjustments.is_empty());
    let result = render(&project("size", vec![api]));
    let compute = &result.files["compute.tf"];
    let cpu_line = compute
        .lines()
        .find(|line| line.trim_start().starts_with("cpu "))
        .unwrap();
    assert!(cpu_line.contains("= \"256\""));
    let memory_line = compute
        .lines()
        .find(|line| line.trim_start().starts_with("memory "))
        .unwrap();
    assert!(memory_line.contains("= \"512\""));
    assert!(
        !result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("Fargate combination"))
    );

    let mut half = unit("half", ComputeKind::Web);
    half.cpu = Some(0.5);
    half.memory_mb = Some(512);
    let size = fargate_size(&half);
    assert_eq!((size.cpu, size.memory), (512, 1024));
    assert_eq!(size.adjustments, vec!["memory 512MiB → 1024MiB"]);
}

#[test]
fn duplicate_labels_cover_datastores_storage_and_suppress_derived_files() {
    let mut datastore_ir = project("dup-ds", vec![unit("api", ComputeKind::Web)]);
    datastore_ir.datastores = vec![
        Datastore {
            name: "db_1".to_string(),
            engine: DatastoreEngine::Postgres,
            version: None,
            detected: true,
        },
        Datastore {
            name: "db-1".to_string(),
            engine: DatastoreEngine::Postgres,
            version: None,
            detected: true,
        },
    ];
    let result = render(&datastore_ir);
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .collect();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("datastore names"));
    assert!(errors[0].message.contains("db-1"));
    for file in ["compute.tf", "network.tf", "data.tf", "outputs.tf"] {
        let content = &result.files[file];
        assert!(content.contains("# TODO(dodeploy):"));
        assert!(!content.contains("resource \"aws_db_instance\""));
        assert!(!content.contains("aws_ecs_cluster"));
        assert!(!content.contains("aws_lb"));
    }
    assert!(!result.files["outputs.tf"].contains("output \""));

    let mut storage_ir = project("dup-storage", vec![unit("api", ComputeKind::Web)]);
    storage_ir.storage = vec![
        StorageNode {
            name: "assets_1".to_string(),
            kind: StorageKind::StaticAssets,
            source: Source::Compose,
            shared_by: Vec::new(),
            size_gb: None,
        },
        StorageNode {
            name: "assets-1".to_string(),
            kind: StorageKind::StaticAssets,
            source: Source::Compose,
            shared_by: Vec::new(),
            size_gb: None,
        },
    ];
    let result = render(&storage_ir);
    assert!(result.diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == DiagnosticSeverity::Error
            && diagnostic.message.contains("storage names")
            && diagnostic.message.contains("assets-1")
    }));
    assert!(!result.files["data.tf"].contains("aws_s3_bucket"));

    let mut cross_ir = project("cross", vec![unit("api_web", ComputeKind::Web)]);
    cross_ir.datastores = vec![Datastore {
        name: "api-web".to_string(),
        engine: DatastoreEngine::Postgres,
        version: None,
        detected: true,
    }];
    let result = render(&cross_ir);
    assert!(result.diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == DiagnosticSeverity::Error
            && diagnostic.message.contains("sanitize to Terraform label")
            && diagnostic.message.contains("api-web")
    }));

    let mut fargate = unit("web_app", ComputeKind::Web);
    fargate.ports = vec![port(80, Some(80), true)];
    let mut runner = unit("web-app", ComputeKind::Web);
    runner.target = Some(ComputeTarget::Apprunner);
    runner.image = Some("public.ecr.aws/x/web:v1".to_string());
    let mut boxed = unit("box", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    let result = render(&project("dup-targets", vec![fargate, runner, boxed]));
    assert!(result.files["compute.tf"].contains("# TODO(dodeploy): service names"));
    assert!(result.files["apprunner.tf"].contains("# TODO(dodeploy):"));
    assert!(result.files["apprunner.tf"].contains("data \"aws_partition\" \"current\" {}"));
    assert!(!result.files["apprunner.tf"].contains("aws_apprunner_service"));
    assert!(!result.files["ec2.tf"].contains("aws_instance"));
    assert!(!result.files["outputs.tf"].contains("output \""));
    assert!(!result.files["network.tf"].contains("aws_lb"));
    let all = result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(all.matches("data \"aws_partition\" \"current\"").count(), 1);
}

#[test]
fn security_groups_keep_app_ingress_and_restrict_egress() {
    let mut proxy = unit("proxy", ComputeKind::Web);
    proxy.ports = vec![port(8080, Some(8080), true)];
    let mut gateway = unit("gateway", ComputeKind::Web);
    gateway.ports = vec![port(3000, None, false)];
    let mut ir = project("minishop", vec![proxy, gateway]);
    ir.network.security_group_rules.push(SecurityGroupRule {
        from: "proxy".to_string(),
        to: "gateway".to_string(),
        port: 3000,
    });
    let result = render(&ir);
    let network = &result.files["network.tf"];
    assert!(network.contains("resource \"aws_security_group_rule\" \"ingress\""));
    assert!(network.contains("source_security_group_id"));
    assert!(network.contains("aws_security_group.service_gateway.id"));
    assert!(attr_matches(network, "cidr_blocks", "[var.vpc_cidr]"));
    assert!(attr_matches(network, "cidr_blocks", "[\"0.0.0.0/0\"]"));
    assert!(attr_matches(network, "from_port", "443"));
    assert!(network.contains("minishop-${var.environment}-gateway-sg"));
    assert!(network.contains("minishop-${var.environment}-alb-sg"));
    let offending_egress = network
        .lines()
        .zip(network.lines().skip(1))
        .any(|(line, next)| {
            line.contains("protocol") && line.contains("\"-1\"") && next.contains("0.0.0.0/0")
        });
    assert!(!offending_egress, "{network}");

    let mut boxed = unit("box", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    let result = render(&project("minishop", vec![boxed]));
    let ec2 = &result.files["ec2.tf"];
    assert!(attr_matches(ec2, "cidr_blocks", "[var.vpc_cidr]"));
    assert!(attr_matches(ec2, "from_port", "80"));
    assert!(attr_matches(ec2, "from_port", "443"));
    assert!(attr_matches(ec2, "from_port", "53"));
    assert!(ec2.contains("minishop-${var.environment}-ec2-box"));
    let offending_egress = ec2.lines().zip(ec2.lines().skip(1)).any(|(line, next)| {
        line.contains("protocol") && line.contains("\"-1\"") && next.contains("0.0.0.0/0")
    });
    assert!(!offending_egress, "{ec2}");
}

#[test]
fn alb_health_checks_and_optional_tls_listeners() {
    let mut proxy = unit("proxy", ComputeKind::Web);
    proxy.image = Some("minishop/proxy:local".to_string());
    proxy.build_context = Some(".".to_string());
    proxy.ports = vec![port(8080, Some(8080), true)];
    proxy.healthcheck = Some(Healthcheck {
        command: vec![
            "CMD-SHELL".to_string(),
            "wget -q -O /dev/null http://127.0.0.1:8080/readyz".to_string(),
        ],
        interval_seconds: 5,
        timeout_seconds: 3,
        retries: 12,
    });
    let result = render(&project("minishop", vec![proxy]));
    let network = &result.files["network.tf"];
    assert!(attr_matches(network, "path", "\"/readyz\""));
    assert!(attr_matches(network, "interval", "5"));
    assert!(attr_matches(network, "timeout", "3"));
    assert!(attr_matches(network, "healthy_threshold", "2"));
    assert!(attr_matches(network, "unhealthy_threshold", "10"));
    assert!(attr_matches(network, "matcher", "\"200-399\""));
    assert!(network.contains("for_each = var.certificate_arn != null ? [443, 80] : [8080]"));
    assert!(network.contains("resource \"aws_lb_listener\" \"proxy_8080\""));
    assert!(network.contains("resource \"aws_lb_listener\" \"proxy_8080_https\""));
    assert!(attr_matches(
        network,
        "ssl_policy",
        "\"ELBSecurityPolicy-TLS13-1-2-2021-06\""
    ));
    assert!(attr_matches(
        network,
        "certificate_arn",
        "var.certificate_arn"
    ));
    assert!(attr_matches(network, "status_code", "\"HTTP_301\""));
    assert!(attr_matches(network, "port", "443"));
    assert!(attr_matches(network, "port", "80"));
    let variables = &result.files["variables.tf"];
    assert!(variables.contains("variable \"certificate_arn\""));
    assert!(variables.contains("= null"));
    assert!(network.contains("minishop-${var.environment}-tg-proxy"));
    let compute = &result.files["compute.tf"];
    assert!(!compute.contains("aws_lb_listener."));
    assert!(compute.contains("aws_ecs_service"));
    assert!(result.diagnostics.iter().any(|diagnostic| {
        diagnostic.severity == DiagnosticSeverity::Warning
            && diagnostic.message.contains("TLS")
            && diagnostic.message.contains("WAF")
    }));

    let mut plain = unit("plain", ComputeKind::Web);
    plain.image = Some("nginx:1.27-alpine".to_string());
    plain.ports = vec![port(80, Some(8080), true)];
    let result = render(&project("minishop", vec![plain]));
    let network = &result.files["network.tf"];
    assert!(attr_matches(network, "path", "\"/\""));
    assert!(attr_matches(network, "interval", "30"));
    assert!(attr_matches(network, "timeout", "5"));
    assert!(attr_matches(network, "unhealthy_threshold", "3"));
}

#[test]
fn cloud_map_rewrites_service_env_urls_and_preserves_others() {
    let mut gateway = unit("gateway", ComputeKind::Web);
    gateway.ports = vec![port(3000, None, false)];
    gateway.env.insert(
        "ORDERS_ENDPOINT".to_string(),
        "http://orders:3001/readyz?x=1".to_string(),
    );
    gateway.env.insert(
        "EXTERNAL".to_string(),
        "https://example.com/api".to_string(),
    );
    gateway.env.insert(
        "DB".to_string(),
        "postgres://orders:pass@orders-db:5432/orders".to_string(),
    );
    gateway
        .env
        .insert("SELF".to_string(), "http://gateway:3000".to_string());
    gateway.env.insert(
        "ADMIN_ENDPOINT".to_string(),
        "http://admin:secret@admin:8080".to_string(),
    );
    let mut orders = unit("orders", ComputeKind::Web);
    orders.ports = vec![port(3001, None, false)];
    orders.env.insert(
        "INVENTORY_ENDPOINT".to_string(),
        "http://inventory:3002".to_string(),
    );
    let mut inventory = unit("inventory", ComputeKind::Web);
    inventory.ports = vec![port(3002, None, false)];
    let mut admin = unit("admin", ComputeKind::Web);
    admin.ports = vec![port(8080, None, false)];
    let mut ir = project("minishop", vec![gateway, orders, inventory, admin]);
    ir.network.service_discovery = true;
    let result = render(&ir);
    let compute = &result.files["compute.tf"];
    assert!(compute.contains("http://orders.minishop.local:3001/readyz?x=1"));
    assert!(compute.contains("http://inventory.minishop.local:3002"));
    assert!(compute.contains("https://example.com/api"));
    assert!(compute.contains("postgres://orders:pass@orders-db:5432/orders"));
    assert!(compute.contains("http://gateway:3000"));
    assert!(compute.contains("http://admin:secret@admin.minishop.local:8080"));
    assert!(!compute.contains("admin.minishop.local:secret@admin"));
    assert!(compute.contains("service_registries"));
    assert!(result.files["network.tf"].contains("minishop.local"));

    ir.network.service_discovery = false;
    let result = render(&ir);
    let compute = &result.files["compute.tf"];
    assert!(compute.contains("http://orders:3001/readyz?x=1"));
    assert!(!compute.contains("orders.minishop.local"));
}

#[test]
fn rds_reconciles_contract_identity_and_lifecycle_controls() {
    let mut orders = unit("orders", ComputeKind::Web);
    orders.ports = vec![port(3001, None, false)];
    let mut ir = project("minishop", vec![orders]);
    ir.datastores = vec![Datastore {
        name: "orders-db".to_string(),
        engine: DatastoreEngine::Postgres,
        version: Some("17".to_string()),
        detected: true,
    }];
    ir.datastore_contracts = vec![DatastoreContract {
        name: "orders-db".to_string(),
        username: Some("orders".to_string()),
        database: Some("orders".to_string()),
    }];
    ir.meta.budget = Budget::Production;
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(attr_matches(data, "username", "\"orders\""));
    assert!(attr_matches(data, "db_name", "\"orders\""));
    assert!(attr_matches(data, "deletion_protection", "true"));
    assert!(attr_matches(data, "multi_az", "true"));
    assert!(attr_matches(data, "backup_retention_period", "30"));
    assert!(attr_matches(data, "skip_final_snapshot", "false"));
    assert!(attr_matches(data, "publicly_accessible", "false"));
    assert!(attr_matches(
        data,
        "identifier",
        "\"minishop-${var.environment}-orders-db\""
    ));
    assert!(attr_matches(
        data,
        "final_snapshot_identifier",
        "\"minishop-${var.environment}-orders-db-final\""
    ));
    assert!(attr_matches(
        data,
        "name",
        "\"minishop-${var.environment}-db-subnets\""
    ));

    ir.meta.budget = Budget::Balanced;
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(attr_matches(data, "backup_retention_period", "7"));
    assert!(attr_matches(data, "deletion_protection", "false"));
    assert!(attr_matches(data, "multi_az", "false"));
    assert!(attr_matches(data, "skip_final_snapshot", "false"));
    assert!(attr_matches(data, "final_snapshot_identifier", "-final"));

    ir.datastore_contracts.clear();
    ir.compute[0].env.insert(
        "PG".to_string(),
        "postgres://shop@orders-db:5432/shop".to_string(),
    );
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(attr_matches(data, "username", "\"shop\""));
    assert!(attr_matches(data, "db_name", "\"shop\""));
    ir.compute[0].env.clear();
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(attr_matches(data, "username", "\"dodeploy\""));
    assert!(!attr_matches(data, "db_name", "\""));
}

#[test]
fn redis_replication_group_uses_tls_auth_and_ha_in_production() {
    let mut orders = unit("orders", ComputeKind::Web);
    orders.ports = vec![port(3001, None, false)];
    orders.env.insert(
        "REDIS_DSN_FILE".to_string(),
        "/run/secrets/redis_dsn".to_string(),
    );
    orders.secrets = vec!["REDIS_DSN_FILE".to_string()];
    let mut ir = project("minishop", vec![orders]);
    ir.datastores = vec![Datastore {
        name: "redis".to_string(),
        engine: DatastoreEngine::Redis,
        version: Some("8-alpine".to_string()),
        detected: true,
    }];
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(data.contains("resource \"aws_elasticache_replication_group\" \"redis\""));
    assert!(!data.contains("aws_elasticache_cluster"));
    assert!(attr_matches(data, "transit_encryption_enabled", "true"));
    assert!(attr_matches(data, "at_rest_encryption_enabled", "true"));
    assert!(attr_matches(data, "auth_token", "var.redis_password"));
    assert!(attr_matches(data, "automatic_failover_enabled", "false"));
    assert!(attr_matches(data, "multi_az_enabled", "false"));
    assert!(attr_matches(data, "num_cache_clusters", "1"));
    assert!(attr_matches(data, "snapshot_retention_limit", "0"));
    assert!(attr_matches(data, "engine", "\"redis\""));
    assert!(attr_matches(data, "node_type", "\"cache.t3.micro\""));
    assert!(attr_matches(
        data,
        "replication_group_id",
        "\"minishop-${var.environment}-redis\""
    ));
    assert!(
        result.files["outputs.tf"]
            .contains("aws_elasticache_replication_group.redis.primary_endpoint_address")
    );
    let variables = &result.files["variables.tf"];
    assert!(variables.contains("variable \"redis_password\""));
    let redis_var = variables
        .split("variable \"redis_password\" {")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert!(!redis_var.contains("default"));
    assert!(redis_var.contains("sensitive"));
    let compute = &result.files["compute.tf"];
    assert!(compute.contains(
        "rediss://:${urlencode(var.redis_password)}@${aws_elasticache_replication_group.redis.primary_endpoint_address}:6379/0"
    ));

    ir.meta.budget = Budget::Production;
    let result = render(&ir);
    let data = &result.files["data.tf"];
    assert!(attr_matches(data, "num_cache_clusters", "2"));
    assert!(attr_matches(data, "automatic_failover_enabled", "true"));
    assert!(attr_matches(data, "multi_az_enabled", "true"));
    assert!(attr_matches(data, "snapshot_retention_limit", "7"));
}

#[test]
fn fargate_secrets_manager_injects_file_contracts_without_plain_paths() {
    let mut orders = unit("orders", ComputeKind::Web);
    orders.ports = vec![port(3001, None, false)];
    orders.env.insert(
        "DATABASE_DSN_FILE".to_string(),
        "/run/secrets/database_dsn".to_string(),
    );
    orders.env.insert(
        "REDIS_DSN_FILE".to_string(),
        "/run/secrets/redis_dsn".to_string(),
    );
    orders
        .env
        .insert("API_KEY".to_string(), "raw-secret".to_string());
    orders.secrets = vec![
        "DATABASE_DSN_FILE".to_string(),
        "REDIS_DSN_FILE".to_string(),
        "API_KEY".to_string(),
    ];
    let mut ir = project("minishop", vec![orders]);
    ir.datastores = vec![
        Datastore {
            name: "orders-db".to_string(),
            engine: DatastoreEngine::Postgres,
            version: Some("17".to_string()),
            detected: true,
        },
        Datastore {
            name: "redis".to_string(),
            engine: DatastoreEngine::Redis,
            version: Some("8-alpine".to_string()),
            detected: true,
        },
    ];
    ir.datastore_contracts = vec![DatastoreContract {
        name: "orders-db".to_string(),
        username: Some("orders".to_string()),
        database: Some("orders".to_string()),
    }];
    let result = render(&ir);
    let all = result
        .files
        .values()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!all.contains("/run/secrets/"));
    assert!(!all.contains("raw-secret"));
    let compute = &result.files["compute.tf"];
    assert!(!compute.contains("{ name = \"DATABASE_DSN_FILE\""));
    assert!(!compute.contains("{ name = \"REDIS_DSN_FILE\""));
    assert!(compute.contains(r#"TODO(dodeploy): "orders": file secret "DATABASE_DSN_FILE""#));
    assert!(compute.contains(
        "{ name = \"DATABASE_DSN\", valueFrom = aws_secretsmanager_secret.secret_orders_database_dsn.arn }"
    ));
    assert!(compute.contains(
        "{ name = \"REDIS_DSN\", valueFrom = aws_secretsmanager_secret.secret_orders_redis_dsn.arn }"
    ));
    assert!(compute.contains(
        "{ name = \"API_KEY\", valueFrom = aws_secretsmanager_secret.secret_orders_api_key.arn }"
    ));
    assert!(attr_matches(
        compute,
        "name",
        "\"minishop-${var.environment}-secret-orders-database-dsn\""
    ));
    assert!(compute.contains(
        "postgres://dodeploy_app:${urlencode(random_password.app_orders-db.result)}@${aws_db_instance.orders-db.address}:5432/orders?sslmode=require"
    ));
    assert!(compute.contains(
        "rediss://:${urlencode(var.redis_password)}@${aws_elasticache_replication_group.redis.primary_endpoint_address}:6379/0"
    ));
    assert!(compute.contains("secret_string = var.orders_API_KEY"));
    assert!(compute.contains("secretsmanager:GetSecretValue"));
    assert!(compute.contains("resource \"aws_iam_role_policy\" \"ecs_secrets\""));
    assert!(compute.contains("aws_iam_role_policy.ecs_secrets"));
    assert!(
        compute
            .contains("depends_on = [aws_secretsmanager_secret_version.secret_orders_database_dsn")
    );
    assert!(result.files["variables.tf"].contains("variable \"orders_API_KEY\""));
    assert!(
        result
            .diagnostics
            .iter()
            .all(|diagnostic| !diagnostic.message.contains("raw-secret"))
    );
    assert_eq!(
        result
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message.contains("file secret"))
            .count(),
        2
    );

    let mut runner = unit("web", ComputeKind::Web);
    runner.target = Some(ComputeTarget::Apprunner);
    runner.image = Some("public.ecr.aws/x/web:v1".to_string());
    runner.env.insert(
        "DATABASE_DSN_FILE".to_string(),
        "/run/secrets/database_dsn".to_string(),
    );
    runner.secrets = vec!["DATABASE_DSN_FILE".to_string()];
    let result = render(&project("minishop", vec![runner]));
    let app = &result.files["apprunner.tf"];
    assert!(
        app.contains("\"DATABASE_DSN\" = aws_secretsmanager_secret.secret_web_database_dsn.arn")
    );
    assert!(result.files["compute.tf"].contains("file secret \"DATABASE_DSN_FILE\""));
    assert!(!app.contains("/run/secrets/"));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("App Runner"))
    );

    let mut boxed = unit("box", ComputeKind::Web);
    boxed.target = Some(ComputeTarget::Ec2);
    boxed.env.insert(
        "DATABASE_DSN_FILE".to_string(),
        "/run/secrets/database_dsn".to_string(),
    );
    boxed.secrets = vec!["DATABASE_DSN_FILE".to_string()];
    let result = render(&project("minishop", vec![boxed]));
    let ec2 = &result.files["ec2.tf"];
    assert!(ec2.contains("-e 'DATABASE_DSN_FILE=/run/secrets/database_dsn'"));
    assert!(ec2.contains(":/run/secrets/database_dsn:ro'"));
    assert!(ec2.contains("aws_secretsmanager_secret.secret_box_database_dsn.arn"));
    assert!(ec2.contains("aws_iam_role_policy.ec2_secrets"));
}

#[test]
fn ecr_repositories_images_and_logging_for_local_builds() {
    let mut proxy = unit("proxy", ComputeKind::Web);
    proxy.image = Some("minishop/proxy:local".to_string());
    proxy.build_context = Some(".".to_string());
    proxy.ports = vec![port(8080, Some(8080), true)];
    let mut worker = unit("worker", ComputeKind::Worker);
    worker.image = None;
    worker.build_context = Some("./worker".to_string());
    let mut external = unit("external", ComputeKind::Worker);
    external.image = Some("ghcr.io/acme/api:2.1.0".to_string());
    let result = render(&project("minishop", vec![proxy, worker, external]));
    let compute = &result.files["compute.tf"];
    assert!(compute.contains("resource \"aws_ecr_repository\" \"proxy\""));
    assert!(compute.contains("resource \"aws_ecr_repository\" \"worker\""));
    assert!(!compute.contains("resource \"aws_ecr_repository\" \"external\""));
    assert!(compute.contains("minishop-${var.environment}-proxy"));
    assert!(compute.contains("image_tag_mutability = \"IMMUTABLE\""));
    assert!(compute.contains("scan_on_push = true"));
    assert!(compute.contains("\"${aws_ecr_repository.proxy.repository_url}:local\""));
    assert!(compute.contains("\"${aws_ecr_repository.worker.repository_url}:latest\""));
    assert!(compute.contains("\"ghcr.io/acme/api:2.1.0\""));
    assert!(compute.contains("resource \"aws_cloudwatch_log_group\" \"proxy\""));
    assert!(attr_matches(
        compute,
        "name",
        "\"/ecs/minishop-${var.environment}-proxy\""
    ));
    assert!(compute.contains("logDriver = \"awslogs\""));
    assert!(compute.contains("aws_cloudwatch_log_group.proxy.name"));
    assert!(compute.contains("\"awslogs-stream-prefix\" = \"ecs\""));
    assert!(compute.contains("AmazonECSTaskExecutionRolePolicy"));
    assert!(compute.contains("docker push"));
    assert!(!compute.contains("TODO(dodeploy)"));
    let variables = &result.files["variables.tf"];
    assert!(!variables.contains("variable \"proxy_image\""));
    assert!(!variables.contains("variable \"worker_image\""));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("certificate_arn"))
    );
}

#[test]
fn production_controls_alarms_naming_and_s3_backend() {
    let mut proxy = unit("proxy", ComputeKind::Web);
    proxy.image = Some("minishop/proxy:local".to_string());
    proxy.build_context = Some(".".to_string());
    proxy.ports = vec![port(8080, Some(8080), true)];
    let mut ir = project("minishop", vec![proxy]);
    ir.datastores = vec![Datastore {
        name: "orders-db".to_string(),
        engine: DatastoreEngine::Postgres,
        version: Some("17".to_string()),
        detected: true,
    }];
    ir.datastore_contracts = vec![DatastoreContract {
        name: "orders-db".to_string(),
        username: Some("orders".to_string()),
        database: Some("orders".to_string()),
    }];
    ir.storage = vec![StorageNode {
        name: "assets".to_string(),
        kind: StorageKind::StaticAssets,
        source: Source::Compose,
        shared_by: Vec::new(),
        size_gb: None,
    }];
    ir.meta.budget = Budget::Production;
    let result = render(&ir);
    let providers = &result.files["providers.tf"];
    assert!(providers.contains("backend \"s3\" {\n    encrypt = true\n  }"));
    assert!(providers.contains("hashicorp/random"));
    let variables = &result.files["variables.tf"];
    assert!(variables.contains("variable \"environment\""));
    assert!(variables.contains("validation"));
    assert!(variables.contains("default     = \"prod\""));
    let network = &result.files["network.tf"];
    assert!(attr_matches(
        network,
        "name",
        "\"minishop-${var.environment}-alb\""
    ));
    assert!(attr_matches(
        network,
        "name",
        "\"minishop-${var.environment}-alb-sg\""
    ));
    assert!(attr_matches(
        network,
        "name",
        "\"minishop-${var.environment}-tg-proxy\""
    ));
    let compute = &result.files["compute.tf"];
    assert!(attr_matches(
        compute,
        "name",
        "\"minishop-${var.environment}-cluster\""
    ));
    assert!(attr_matches(
        compute,
        "family",
        "\"minishop-${var.environment}-proxy\""
    ));
    assert!(attr_matches(
        compute,
        "name",
        "\"minishop-${var.environment}-ecs-execution\""
    ));
    assert!(compute.contains("deployment_circuit_breaker"));
    assert!(compute.contains("enable   = true"));
    assert!(compute.contains("rollback = true"));
    assert!(attr_matches(
        compute,
        "name",
        "\"/ecs/minishop-${var.environment}-proxy\""
    ));
    assert!(attr_matches(
        compute,
        "name",
        "\"minishop-${var.environment}-alerts\""
    ));
    assert!(compute.contains("HTTPCode_ELB_5XX_Count"));
    assert!(compute.contains("CPUUtilization"));
    assert!(compute.contains("aws_sns_topic.alerts.arn"));
    assert!(compute.contains("aws_lb.main.arn_suffix"));
    assert!(compute.contains("aws_db_instance.orders-db.identifier"));
    assert!(compute.contains("aws_sns_topic_subscription"));
    assert!(attr_matches(
        compute,
        "alarm_name",
        "\"minishop-${var.environment}-alb-5xx\""
    ));
    let data = &result.files["data.tf"];
    assert!(attr_matches(
        data,
        "identifier",
        "\"minishop-${var.environment}-orders-db\""
    ));
    assert!(data.contains("resource \"random_id\" \"bucket_assets\""));
    assert!(attr_matches(data, "byte_length", "3"));
    assert!(data.contains("${random_id.bucket_assets.hex}"));
    assert!(data.contains("minishop-${var.environment}-assets"));

    ir.meta.budget = Budget::Balanced;
    let result = render(&ir);
    assert!(!result.files["providers.tf"].contains("backend \"s3\""));
}

#[test]
fn scoped_names_avoid_truncation_collisions_and_reserved_vars() {
    let ir = project("orders-service-with-long-name", Vec::new());
    let first = scoped_template(&ir, "tg-orders-service_8080", 32);
    let second = scoped_template(&ir, "tg-orders-service_8081", 32);
    assert_ne!(first, second);
    let rendered_first =
        expand_default_names(&first, &ir.meta.name).replace("${var.environment}", "dev");
    let rendered_second =
        expand_default_names(&second, &ir.meta.name).replace("${var.environment}", "dev");
    assert!(rendered_first.len() <= 32, "{rendered_first}");
    assert!(rendered_second.len() <= 32, "{rendered_second}");
    assert_eq!(secret_var_name("db", "password"), "db_password_secret");
    assert_ne!(secret_var_name("db", "password"), "db_password");
}

#[test]
fn multi_route_tls_uses_unique_host_ports_without_redirect() {
    let mut frontend = unit("frontend", ComputeKind::Web);
    frontend.image = Some("nginx:1.27".to_string());
    frontend.ports = vec![port(80, Some(80), true)];
    let mut backend = unit("backend", ComputeKind::Web);
    backend.image = Some("nginx:1.27".to_string());
    backend.ports = vec![port(8080, Some(8080), true)];
    let result = render(&project("multi", vec![frontend, backend]));
    let network = result.files.get("network.tf").unwrap();
    assert!(network.contains("resource \"aws_lb_listener\" \"frontend_80_https\""));
    assert!(network.contains("resource \"aws_lb_listener\" \"backend_8080_https\""));
    assert!(!network.contains("resource \"aws_lb_listener\" \"http_redirect\""));
    assert!(
        !network
            .lines()
            .any(|line| line.trim_start().starts_with("port") && line.trim_end().ends_with("= 443"))
    );
}
