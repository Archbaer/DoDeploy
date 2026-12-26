use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const PROVIDERS: [&str; 3] = ["aws", "gcp", "azure"];

struct Fixture {
    temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            temp: tempfile::tempdir().unwrap(),
        }
    }

    fn out(&self) -> PathBuf {
        self.temp.path().join("out")
    }

    fn generate(&self, provider: &str, stores: &[&str], extra: &[&str]) -> (i32, Value) {
        self.generate_at(provider, stores, &self.out(), extra)
    }

    fn generate_at(
        &self,
        provider: &str,
        stores: &[&str],
        out: &Path,
        extra: &[&str],
    ) -> (i32, Value) {
        let mut services = serde_json::Map::new();
        services.insert(
            "web".to_string(),
            json!({"image": "ghcr.io/example/web:1.0"}),
        );
        for store in stores {
            let image = if store.starts_with("cache") {
                "redis:7"
            } else {
                "postgres:16"
            };
            services.insert((*store).to_string(), json!({"image": image}));
        }
        let input = self.temp.path().join("compose.yaml");
        fs::write(
            &input,
            json!({"name": "demo", "services": services}).to_string(),
        )
        .unwrap();
        run(
            &[
                "generate",
                input.to_str().unwrap(),
                "--provider",
                provider,
                "--budget",
                "balanced",
                "--no-interview",
                "--out",
                out.to_str().unwrap(),
                "--json",
            ],
            extra,
        )
    }
}

fn run(args: &[&str], extra: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
        .args(args)
        .args(extra)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().last().unwrap_or("");
    let value = serde_json::from_str(line).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}; stdout={stdout}; stderr={}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap(), value)
}

fn ok(result: (i32, Value)) -> Value {
    assert_eq!(result.0, 0, "{}", result.1);
    result.1
}

fn manifest(out: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(out.join(".dodeploy-manifest.json")).unwrap()).unwrap()
}

fn snapshot(out: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(out)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

fn mcp(arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "dodeploy_generate", "arguments": arguments}
    });
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn db_resource(provider: &str) -> &'static str {
    match provider {
        "aws" => "aws_db_instance",
        "gcp" => "google_sql_database_instance",
        "azure" => "azurerm_postgresql_flexible_server",
        _ => unreachable!(),
    }
}

fn cache_resource(provider: &str) -> &'static str {
    match provider {
        "aws" => "aws_elasticache_replication_group",
        "gcp" => "google_redis_instance",
        "azure" => "azurerm_redis_cache",
        _ => unreachable!(),
    }
}

fn region(provider: &str) -> &'static str {
    match provider {
        "aws" => "eu-west-1",
        "gcp" => "europe-west1",
        "azure" => "westeurope",
        _ => unreachable!(),
    }
}

fn backend(provider: &str) -> Value {
    match provider {
        "aws" => json!({"type":"s3","config":{
            "bucket":"existing-state","key":"demo/terraform.tfstate",
            "region":"eu-west-1","encrypt":true,"dynamodb_table":"existing-locks"
        }}),
        "gcp" => json!({"type":"gcs","config":{"bucket":"existing-state","prefix":"demo"}}),
        "azure" => json!({"type":"azurerm","config":{
            "resource_group_name":"state","storage_account_name":"existingstate",
            "container_name":"tfstate","key":"demo.tfstate","use_azuread_auth":true
        }}),
        _ => unreachable!(),
    }
}

fn compose(stores: bool, extra_service: bool) -> Value {
    let mut services = json!({
        "web": {"image":"ghcr.io/example/web:1.0"}
    });
    if stores {
        services["web"]["depends_on"] = json!(["db", "cache"]);
        services["web"]["environment"] = json!({
            "DATABASE_DSN":"postgres://saasadmin:SyntheticPass123@db:5432/saas",
            "DB_HOST":"db",
            "DB_USER":"saasadmin",
            "DB_NAME":"saas"
        });
        services["db"] = json!({"image":"postgres:16","environment":{
            "POSTGRES_USER":"saasadmin","POSTGRES_DB":"saas"
        }});
        services["cache"] = json!({"image":"redis:7"});
    }
    if extra_service {
        services["worker"] = json!({"image":"ghcr.io/example/worker:1.0"});
    }
    json!({"name":"demo","services":services})
}

impl Fixture {
    fn input(&self, input: &Value) -> PathBuf {
        let path = self.temp.path().join("input.yaml");
        fs::write(&path, input.to_string()).unwrap();
        path
    }

    fn custom(
        &self,
        provider: &str,
        budget: &str,
        input: &Value,
        out: &Path,
        extra: &[&str],
    ) -> (i32, Value) {
        let path = self.input(input);
        run(
            &[
                "generate",
                path.to_str().unwrap(),
                "--provider",
                provider,
                "--budget",
                budget,
                "--no-interview",
                "--out",
                out.to_str().unwrap(),
                "--json",
            ],
            extra,
        )
    }
}

fn terraform(out: &Path) -> String {
    let mut files: Vec<_> = fs::read_dir(out)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "tf"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

fn resource(content: &str, kind: &str, label: &str) -> String {
    let header = format!("resource \"{kind}\" \"{label}\" {{");
    let start = content
        .find(&header)
        .unwrap_or_else(|| panic!("missing {header}\n{content}"));
    let rest = &content[start..];
    let end = rest.find("\n}").unwrap() + 2;
    rest[..end].to_string()
}

fn assert_deferred(result: &Value, expected: &str) {
    assert!(
        result["deferred"]
            .as_array()
            .unwrap_or_else(|| panic!("{result}"))
            .iter()
            .any(|item| item.as_str().unwrap().contains(expected)),
        "missing deferred diagnostic {expected:?}: {result}"
    );
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
}

#[test]
fn regeneration_reports_removed_state_and_deployment_changes() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        let full = compose(true, false);
        let empty = compose(false, false);
        let initial = ok(f.custom(provider, "production", &full, &f.out(), &[]));
        assert!(
            !initial
                .to_string()
                .contains("regeneration removes stateful"),
            "{initial}"
        );
        let before = snapshot(&f.out());

        let preview = ok(f.custom(
            provider,
            "balanced",
            &empty,
            &f.out(),
            &["--preview", "--region", region(provider)],
        ));
        for expected in [
            "regeneration removes stateful resources",
            "Terraform backend changes",
            "deployment region changes",
            "deployment budget changes from production to balanced",
        ] {
            assert_deferred(&preview, expected);
        }
        let text = preview["deferred"].to_string();
        assert!(
            text.contains(&format!("{}.db", db_resource(provider))),
            "{preview}"
        );
        assert!(
            text.contains(&format!("{}.cache", cache_resource(provider))),
            "{preview}"
        );
        assert_eq!(snapshot(&f.out()), before);

        let input = f.input(&empty);
        let result = mcp(json!({
            "path":input,"provider":provider,"budget":"balanced",
            "out":f.out(),"preview":true
        }));
        assert_deferred(&result, "regeneration removes stateful resources");
        assert_deferred(&result, "Terraform backend changes");

        let spec = f.temp.path().join("spec.json");
        write_json(
            &spec,
            &json!({
                "meta":{"name":"demo","provider":provider,"region":region(provider),"budget":"balanced"},
                "compute":[{"name":"web","source":"compose","kind":"worker","image":"ghcr.io/example/web:1.0"}]
            }),
        );
        let output = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
            .args([
                "generate",
                "--spec",
                spec.to_str().unwrap(),
                "--provider",
                provider,
                "--budget",
                "balanced",
                "--protocol",
                "ndjson",
                "--preview",
                "--out",
                f.out().to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let ndjson = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{ndjson}");
        assert!(
            ndjson.contains("regeneration removes stateful resources"),
            "{ndjson}"
        );
        assert!(ndjson.contains("Terraform backend changes"), "{ndjson}");

        let (status, failed) = f.custom(
            provider,
            "balanced",
            &empty,
            &f.out(),
            &["--preview", "--fail-on-deferred"],
        );
        assert_ne!(status, 0, "{failed}");
        assert_eq!(snapshot(&f.out()), before);

        let separate = f.temp.path().join("separate");
        let migrated = ok(f.custom(
            provider,
            "production",
            &empty,
            &separate,
            &["--previous-out", f.out().to_str().unwrap()],
        ));
        assert_deferred(&migrated, "regeneration removes stateful resources");

        let written = ok(f.custom(provider, "balanced", &empty, &f.out(), &[]));
        assert_deferred(&written, "regeneration removes stateful resources");
        let repeated = ok(f.custom(provider, "balanced", &empty, &f.out(), &[]));
        assert!(
            !repeated["deferred"]
                .to_string()
                .contains("regeneration removes stateful resources"),
            "{repeated}"
        );
    }
}

#[test]
fn legacy_output_reports_backend_and_region_changes() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        let full = compose(true, false);
        ok(f.custom(provider, "production", &full, &f.out(), &[]));
        let current = manifest(&f.out());
        write_json(
            &f.out().join(".dodeploy-manifest.json"),
            &json!({"schemaVersion":1,"files":current["files"]}),
        );
        let result = ok(f.custom(
            provider,
            "balanced",
            &full,
            &f.out(),
            &["--preview", "--region", region(provider)],
        ));
        assert_deferred(&result, "Terraform backend changes");
        assert_deferred(&result, "deployment region changes");
        assert_deferred(&result, "deployment budget changes");

        fs::remove_file(f.out().join(".dodeploy-manifest.json")).unwrap();
        let untracked = ok(f.custom(
            provider,
            "production",
            &compose(false, false),
            &f.out(),
            &["--preview"],
        ));
        assert_deferred(&untracked, "regeneration removes stateful resources");
    }
}

#[test]
fn aws_production_datastores_prevent_destruction() {
    let f = Fixture::new();
    let mut input = compose(true, false);
    input["services"]["documents"] = json!({"image":"mongo:7"});
    ok(f.custom("aws", "production", &input, &f.out(), &[]));
    let content = terraform(&f.out());
    for (kind, label) in [
        ("aws_db_instance", "db"),
        ("aws_elasticache_replication_group", "cache"),
        ("aws_docdb_cluster", "documents"),
    ] {
        let block = resource(&content, kind, label);
        assert!(block.contains("prevent_destroy = true"), "{block}");
        assert_eq!(block.matches("lifecycle {").count(), 1, "{block}");
    }
    ok(f.custom("aws", "balanced", &input, &f.out(), &[]));
    let content = terraform(&f.out());
    for (kind, label) in [
        ("aws_db_instance", "db"),
        ("aws_elasticache_replication_group", "cache"),
        ("aws_docdb_cluster", "documents"),
    ] {
        assert!(!resource(&content, kind, label).contains("prevent_destroy = true"));
    }
}

#[test]
fn persistent_settings_survive_repeated_regeneration() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        let address = format!("{}.db", db_resource(provider));
        let identifier = if provider == "aws" {
            "identifier"
        } else {
            "name"
        };
        let mut resources = json!({
            address.clone(): {
                identifier: "existing-database",
                "prevent_destroy": true
            }
        });
        let mut settings = json!({
            "provider":provider,
            "region":region(provider),
            "databases":{"db":{"username":"legacyuser","database":"legacydb"}},
            "passwordVariables":{"db":"existing_database_password"},
            "backend":backend(provider)
        });
        match provider {
            "aws" => {
                settings["environment"] = json!("dev");
                resources[&address]["storage_encrypted"] = json!(false);
                resources["aws_db_subnet_group.main"] = json!({"name_prefix":"existing-"});
            }
            "azure" => {
                settings["environment"] = json!("dev");
                settings["azureLegacyContainerApps"] = json!(true);
                resources["azurerm_resource_group.main"] = json!({"name":"existing-group"});
            }
            _ => {}
        }
        settings["resources"] = resources;
        let external = f.temp.path().join("settings.json");
        write_json(&external, &settings);
        let full = compose(true, false);

        let preview = ok(f.custom(
            provider,
            "production",
            &full,
            &f.out(),
            &["--preview", "--settings", external.to_str().unwrap()],
        ));
        assert!(!f.out().exists());
        assert!(
            preview.to_string().contains("existing-database"),
            "{preview}"
        );

        let initial = ok(f.custom(
            provider,
            "production",
            &full,
            &f.out(),
            &["--settings", external.to_str().unwrap()],
        ));
        let saved = f.out().join(".dodeploy-settings.json");
        assert_eq!(fs::read(&saved).unwrap(), fs::read(&external).unwrap());
        if provider == "aws" {
            assert_deferred(&initial, "retains unencrypted storage");
        }
        fs::remove_file(&external).unwrap();

        for extra_service in [true, false, true] {
            let input = compose(true, extra_service);
            let result = ok(f.custom(provider, "production", &input, &f.out(), &[]));
            assert!(
                !result.to_string().contains("destination conflict"),
                "{result}"
            );
            let content = terraform(&f.out());
            let db = resource(&content, db_resource(provider), "db");
            assert!(db.contains("existing-database"), "{db}");
            assert!(db.contains("prevent_destroy = true"), "{db}");
            assert!(db.contains("var.existing_database_password"), "{db}");
            assert!(content.contains("existing-state") || content.contains("existingstate"));
            assert!(content.contains("legacydb"), "{content}");
            assert!(content.contains("legacyuser"), "{content}");
            assert!(!content.contains("\"saasadmin\""), "{content}");
            assert!(!content.contains("\"saas\""), "{content}");
            assert_eq!(manifest(&f.out())["region"], region(provider));
            if provider != "gcp" {
                let variables = fs::read_to_string(f.out().join("variables.tf")).unwrap();
                let environment = variables
                    .split("variable \"environment\" {")
                    .nth(1)
                    .unwrap()
                    .split("\n}")
                    .next()
                    .unwrap();
                assert!(environment.contains("\"dev\""), "{environment}");
            }
            if provider == "aws" {
                assert!(
                    db.contains("storage_encrypted")
                        && db.lines().any(|line| {
                            line.contains("storage_encrypted") && line.trim_end().ends_with("false")
                        })
                );
                let group = resource(&content, "aws_db_subnet_group", "main");
                assert!(group.contains("name_prefix"), "{group}");
                assert!(
                    !group
                        .lines()
                        .any(|line| line.trim_start().starts_with("name "))
                );
            }
            if provider == "azure" {
                assert!(content.contains("existing-group"));
            }
            let before = snapshot(&f.out());
            ok(f.custom(provider, "production", &input, &f.out(), &[]));
            assert_eq!(snapshot(&f.out()), before);
        }

        let input = f.input(&compose(true, false));
        let result = mcp(json!({
            "path":input,"provider":provider,"budget":"balanced","out":f.out()
        }));
        assert_ne!(result["status"], "error", "{result}");
        assert!(terraform(&f.out()).contains("existing-database"));
        assert!(terraform(&f.out()).contains(backend(provider)["type"].as_str().unwrap()));

        let separate = f.temp.path().join("separate");
        let result = mcp(json!({
            "path":input,"provider":provider,"budget":"production",
            "out":separate,"previousOut":f.out()
        }));
        assert_ne!(result["status"], "error", "{result}");
        assert_eq!(
            fs::read(separate.join(".dodeploy-settings.json")).unwrap(),
            fs::read(&saved).unwrap()
        );
        assert!(terraform(&separate).contains("existing-database"));

        let third = f.temp.path().join("third");
        let result = mcp(json!({
            "path":input,"provider":provider,"budget":"balanced",
            "out":third,"settings":saved
        }));
        assert_ne!(result["status"], "error", "{result}");
        assert!(third.join(".dodeploy-settings.json").exists());
    }
}

#[test]
fn invalid_persistent_settings_preserve_existing_output() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        ok(f.generate(provider, &["db"], &[]));
        let path = f.out().join(".dodeploy-settings.json");
        let address = format!("{}.db", db_resource(provider));
        let invalid = [
            json!({"provider":provider,"unknown":true}),
            json!({"provider":provider,"databases":{"missing":{"username":"legacy"}}}),
            json!({"provider":provider,"resources":{
                format!("{}.missing", db_resource(provider)):{"prevent_destroy":true}
            }}),
            json!({"provider":provider,"resources":{
                address.clone():{"unsupported":"value"}
            }}),
            json!({"provider":provider,"resources":{
                address.clone():{"prevent_destroy":"true"}
            }}),
            json!({"provider":provider,"backend":{
                "type":"local","config":{"access_key":"credential"}
            }}),
            json!({"provider":provider,"passwordVariables":{"db":"region"}}),
            json!({"provider":if provider == "aws" {"gcp"} else {"aws"}}),
        ];
        for settings in invalid {
            write_json(&path, &settings);
            let before = snapshot(&f.out());
            let (status, result) = f.generate(provider, &["db"], &["--force"]);
            assert_ne!(status, 0, "{settings}: {result}");
            assert_eq!(snapshot(&f.out()), before);
            let (status, result) = f.generate(provider, &["db"], &["--preview"]);
            assert_ne!(status, 0, "{settings}: {result}");
            assert_eq!(snapshot(&f.out()), before);
        }

        write_json(
            &path,
            &json!({"provider":provider,"backend":{"type":"local"}}),
        );
        let external = f.temp.path().join("other.json");
        write_json(&external, &json!({"provider":provider}));
        let before = snapshot(&f.out());
        let (status, result) = f.generate(
            provider,
            &["db"],
            &["--settings", external.to_str().unwrap()],
        );
        assert_ne!(status, 0, "{result}");
        assert_eq!(snapshot(&f.out()), before);

        // Explicit region overrides take precedence for a single generation.
        write_json(
            &path,
            &json!({"provider":provider,"region":region(provider),"backend":{"type":"local"}}),
        );
        ok(f.generate(provider, &["db"], &[]));
        assert_eq!(manifest(&f.out())["region"], region(provider));
        assert!(terraform(&f.out()).contains("backend \"local\""));
    }
}

#[test]
fn custom_terraform_references_to_removed_resources_are_reported() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        ok(f.generate(provider, &["db", "cache"], &[]));
        let cache = format!("{}.cache", cache_resource(provider));
        let db = format!("{}.db", db_resource(provider));
        let hcl = format!(
            "output \"team_cache\" {{\n  value = {cache}.id\n}}\n\noutput \"team_db\" {{\n  value = \"${{{db}.id}}\"\n}}\n"
        );
        let json_file = json!({
            "output":{"json_cache":{"value":format!("${{{cache}.id}}")}}
        })
        .to_string();
        let ignored = format!(
            "# {cache}.id\n/* {cache}.id */\noutput \"literal\" {{\n  value = \"{cache}.id\"\n}}\n\nremoved {{\n  from = {cache}\n  lifecycle {{\n    destroy = false\n  }}\n}}\n"
        );
        fs::write(f.out().join("team.tf"), &hcl).unwrap();
        fs::write(f.out().join("team-json.tf.json"), &json_file).unwrap();
        fs::write(f.out().join("migration.tf"), &ignored).unwrap();

        let unchanged = ok(f.generate(provider, &["db", "cache"], &["--preview"]));
        assert!(
            !unchanged
                .to_string()
                .contains("references removed addresses"),
            "{unchanged}"
        );
        let preview = ok(f.generate(provider, &["db"], &["--preview"]));
        assert_deferred(&preview, "custom Terraform file team.tf");
        assert_deferred(&preview, "custom Terraform file team-json.tf.json");
        let written = ok(f.generate(provider, &["db"], &[]));
        assert_deferred(&written, "custom Terraform file team.tf");
        assert_deferred(&written, "custom Terraform file team-json.tf.json");
        assert!(
            !written
                .to_string()
                .contains("custom Terraform file migration.tf"),
            "{written}"
        );
        assert_eq!(fs::read_to_string(f.out().join("team.tf")).unwrap(), hcl);
        assert_eq!(
            fs::read_to_string(f.out().join("team-json.tf.json")).unwrap(),
            json_file
        );

        let target = if provider == "aws" { "gcp" } else { "aws" };
        let switched = ok(f.generate(target, &["db"], &["--allow-provider-change"]));
        assert_deferred(&switched, "custom Terraform file team.tf");
        assert!(switched["deferred"].to_string().contains(&db), "{switched}");
    }
}

#[test]
fn crlf_only_changes_are_accepted_and_content_edits_remain_protected() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        ok(f.generate(provider, &["db", "cache"], &[]));
        let original = snapshot(&f.out());
        for (name, content) in &original {
            let text = String::from_utf8(content.clone()).unwrap();
            fs::write(f.out().join(name), text.replace('\n', "\r\n")).unwrap();
        }
        let crlf = snapshot(&f.out());
        let preview = ok(f.generate(provider, &["db", "cache"], &["--preview"]));
        assert!(
            !preview.to_string().contains("destination conflict"),
            "{preview}"
        );
        assert_eq!(snapshot(&f.out()), crlf);

        ok(f.generate(provider, &["db", "cache"], &[]));
        let regenerated = snapshot(&f.out());
        assert_eq!(regenerated.len(), original.len());
        for (name, content) in &original {
            if name == ".dodeploy-manifest.json" {
                // An equivalent manifest may retain its original line endings.
                assert_eq!(
                    serde_json::from_slice::<Value>(&regenerated[name]).unwrap(),
                    serde_json::from_slice::<Value>(content).unwrap()
                );
            } else {
                assert_eq!(
                    String::from_utf8_lossy(&regenerated[name]),
                    String::from_utf8_lossy(content),
                    "{name}"
                );
            }
        }

        // A changed regeneration and deletion of obsolete files also accept CRLF.
        for (name, content) in &original {
            let text = String::from_utf8(content.clone()).unwrap();
            fs::write(f.out().join(name), text.replace('\n', "\r\n")).unwrap();
        }
        ok(f.generate(provider, &["db"], &[]));

        let path = f.out().join("data.tf");
        let edited = format!(
            "{}# manual change\r\n",
            fs::read_to_string(&path).unwrap().replace('\n', "\r\n")
        );
        fs::write(&path, edited).unwrap();
        let before = snapshot(&f.out());
        let preview = ok(f.generate(provider, &["db"], &["--preview"]));
        assert_deferred(&preview, "destination conflict");
        assert!(preview.to_string().contains("data.tf"), "{preview}");
        assert!(
            preview.to_string().contains("preview diff for data.tf"),
            "{preview}"
        );
        assert!(preview.to_string().contains("# manual change"), "{preview}");
        assert_eq!(snapshot(&f.out()), before);

        let (status, result) = f.generate(provider, &["db"], &[]);
        assert_ne!(status, 0, "{result}");
        assert_eq!(snapshot(&f.out()), before);

        let input = f.temp.path().join("compose.yaml");
        let result = mcp(json!({
            "path":input,"provider":provider,"budget":"balanced",
            "out":f.out(),"preview":true
        }));
        assert_deferred(&result, "destination conflict");
        assert_eq!(snapshot(&f.out()), before);

        ok(f.generate(provider, &["db"], &["--force"]));
        let clean = ok(f.generate(provider, &["db"], &["--preview"]));
        assert!(
            !clean.to_string().contains("destination conflict"),
            "{clean}"
        );
        assert!(!clean.to_string().contains("preview diff for"), "{clean}");
    }
}

#[test]
fn previews_report_unmanaged_and_provider_conflicts_without_writing() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        let initial = ok(f.generate(provider, &["db"], &["--preview"]));
        assert!(
            !initial.to_string().contains("destination conflict"),
            "{initial}"
        );
        assert!(!f.out().exists());

        fs::create_dir(f.out()).unwrap();
        fs::write(f.out().join("data.tf"), "# unmanaged file\n").unwrap();
        let before = snapshot(&f.out());
        let preview = ok(f.generate(provider, &["db"], &["--preview"]));
        assert_deferred(&preview, "destination conflict");
        assert_eq!(snapshot(&f.out()), before);

        fs::remove_file(f.out().join("data.tf")).unwrap();
        ok(f.generate(provider, &["db"], &[]));
        let target = if provider == "azure" { "aws" } else { "azure" };
        let before = snapshot(&f.out());
        let preview = ok(f.generate(target, &["db"], &["--preview"]));
        assert!(
            preview["deferred"]
                .to_string()
                .contains("refusing to switch"),
            "{preview}"
        );
        assert_eq!(snapshot(&f.out()), before);
    }
}
