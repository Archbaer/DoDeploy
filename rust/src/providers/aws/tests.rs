use super::*;
use crate::ir::{ComputeUnit, Datastore, Meta, NetworkIR, Port, Source, StorageNode};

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
    assert!(result.diagnostics.is_empty());
    assert!(result.files["providers.tf"].contains("version = \"~> 5.0\""));
    assert!(result.files["variables.tf"].contains("default = \"l1-web\""));
    assert!(result.files["network.tf"].contains("resource \"aws_lb_listener\" \"web_8080\""));
    assert!(
        result.files["network.tf"].contains("resource \"aws_security_group_rule\" \"ingress_0\"")
    );
    assert!(result.files["compute.tf"].contains("resource \"aws_ecs_service\" \"web\""));
    assert!(
        result.files["compute.tf"]
            .contains("portMappings = [{ containerPort = 80, protocol = \"tcp\" }]")
    );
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
        "section \"stateful\" failed: stateful service(s) \"legacy\": EC2/ASG rendering is not yet supported by this renderer"
    );
    assert!(
        result.files["compute.tf"]
            .contains("# TODO(dodeploy): section \"stateful\" failed to render")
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
    assert!(!has_unescaped_marker(ec2, "${", '$'));
    assert!(!has_unescaped_marker(ec2, "%{", '%'));

    let mut builder = unit("builder", ComputeKind::Web);
    builder.target = Some(ComputeTarget::Ec2);
    builder.image = None;
    let result = render(&project("tpl", vec![builder]));
    assert!(result.files["ec2.tf"].contains("'${var.builder_image}'"));
    assert!(!result.files["ec2.tf"].contains("$${var.builder_image}"));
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
    assert!(ec2.contains(
        "# TODO(dodeploy): \"box\" secret \"API_TOKEN\": value intentionally omitted; provision it on the host and pass it with -e API_TOKEN (no value) or docker --env-file"
    ));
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
