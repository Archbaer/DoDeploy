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

    fn spec(&self, spec: Value, extra: &[&str]) -> (i32, Value) {
        let input = self.temp.path().join("spec.json");
        fs::write(&input, spec.to_string()).unwrap();
        let out = self.out();
        run(
            &[
                "generate",
                "--spec",
                input.to_str().unwrap(),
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

fn passwords(data: &str) -> BTreeMap<String, String> {
    let mut result = BTreeMap::new();
    let mut current = None;
    for line in data.lines() {
        if let Some(rest) = line.strip_prefix("resource ") {
            let labels: Vec<_> = rest.split('"').skip(1).step_by(2).collect();
            current = match labels.as_slice() {
                [
                    "aws_db_instance"
                    | "aws_docdb_cluster"
                    | "aws_elasticache_replication_group"
                    | "google_sql_database_instance"
                    | "azurerm_postgresql_flexible_server"
                    | "azurerm_mysql_flexible_server",
                    label,
                ] => Some((*label).to_string()),
                _ => None,
            };
        }
        if let Some(label) = &current
            && let Some((key, value)) = line.split_once('=')
            && matches!(
                key.trim(),
                "password"
                    | "master_password"
                    | "auth_token"
                    | "root_password"
                    | "administrator_password"
            )
        {
            result.insert(label.clone(), value.trim().to_string());
        }
    }
    result
}

fn read_passwords(out: &Path) -> BTreeMap<String, String> {
    passwords(&fs::read_to_string(out.join("data.tf")).unwrap())
}

#[test]
fn password_variables_survive_adding_reordering_and_removing_datastores() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        ok(f.generate(provider, &["db", "cache"], &[]));
        let initial = read_passwords(&f.out());
        assert_eq!(initial["db"], "var.db_password", "{provider}");
        if provider == "aws" {
            assert_eq!(initial["cache"], "var.redis_password");
        }

        let steps: &[&[&str]] = &[
            &["analytics", "db", "cache-two", "cache"],
            &["cache", "db", "cache-two", "analytics"],
            &["analytics", "cache-two"],
            &["reports", "analytics", "cache-two", "cache-three"],
            &[
                "db",
                "reports",
                "analytics",
                "cache",
                "cache-two",
                "cache-three",
            ],
        ];
        let mut known = initial;
        for step in steps {
            let preview = ok(f.generate(provider, step, &["--preview"]));
            ok(f.generate(provider, step, &[]));
            let actual = read_passwords(&f.out());
            assert_eq!(
                actual,
                passwords(preview["preview"]["data.tf"].as_str().unwrap()),
                "{provider}: preview differs"
            );
            for (name, variable) in &actual {
                if let Some(previous) = known.get(name) {
                    assert_eq!(variable, previous, "{provider}: {name}");
                } else {
                    assert!(
                        !known.values().any(|used| used == variable),
                        "{provider}: {name} reused {variable}"
                    );
                    known.insert(name.clone(), variable.clone());
                }
            }
            let variables = fs::read_to_string(f.out().join("variables.tf")).unwrap();
            for variable in actual.values() {
                let name = variable.strip_prefix("var.").unwrap();
                assert_eq!(
                    variables.matches(&format!("variable \"{name}\"")).count(),
                    1,
                    "{provider}: {name}"
                );
            }
            let recorded = manifest(&f.out());
            assert_eq!(
                recorded["passwordVariables"]["database:db"]["variable"],
                "db_password"
            );
        }
    }
}

#[test]
fn new_multiple_datastores_use_order_independent_password_variables() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        let first = ok(f.generate(
            provider,
            &["db", "analytics", "cache", "cache-two"],
            &["--preview"],
        ));
        let second = ok(f.generate(
            provider,
            &["cache-two", "analytics", "cache", "db"],
            &["--preview"],
        ));
        let a = passwords(first["preview"]["data.tf"].as_str().unwrap());
        let b = passwords(second["preview"]["data.tf"].as_str().unwrap());
        assert_eq!(a, b, "{provider}");
        assert_eq!(a["db"], "var.db_admin_password", "{provider}");
        assert_eq!(a["analytics"], "var.analytics_admin_password", "{provider}");
        assert!(!f.out().exists());
    }
}

fn make_legacy(out: &Path, provider: &str, remove_manifest: bool) {
    // Recreate the ordering-dependent mappings emitted by earlier releases.
    let data_path = out.join("data.tf");
    let data = fs::read_to_string(&data_path).unwrap();
    let legacy = data
        .replace("var.db_admin_password", "var.db_password")
        .replace(
            "var.analytics_admin_password",
            if provider == "gcp" {
                "var.db_password"
            } else {
                "var.analytics_admin_password"
            },
        )
        .replace("var.cache_redis_password", "var.redis_password");
    fs::write(&data_path, legacy).unwrap();
    let path = out.join(".dodeploy-manifest.json");
    if remove_manifest {
        fs::remove_file(path).unwrap();
    } else {
        let mut value = manifest(out);
        let object = value.as_object_mut().unwrap();
        for key in [
            "provider",
            "budget",
            "region",
            "generatorVersion",
            "passwordVariables",
        ] {
            object.remove(key);
        }
        fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }
}

#[test]
fn legacy_manifests_and_untracked_output_preserve_password_mappings() {
    for provider in PROVIDERS {
        for remove_manifest in [false, true] {
            let f = Fixture::new();
            ok(f.generate(provider, &["db", "analytics", "cache", "cache-two"], &[]));
            make_legacy(&f.out(), provider, remove_manifest);
            let before = read_passwords(&f.out());

            let upgrade = f.temp.path().join("upgrade");
            let old = f.out();
            ok(f.generate_at(
                provider,
                &["analytics", "db", "cache-two", "cache"],
                &upgrade,
                &["--previous-out", old.to_str().unwrap()],
            ));
            assert_eq!(read_passwords(&upgrade), before, "{provider}");

            // The synthetic legacy files differ from their recorded checksums.
            ok(f.generate(
                provider,
                &["analytics", "db", "cache-two", "cache"],
                &["--force"],
            ));
            assert_eq!(read_passwords(&f.out()), before, "{provider}");
            ok(f.generate(provider, &["analytics", "db", "cache-two", "cache"], &[]));
            assert_eq!(read_passwords(&f.out()), before, "{provider}");
            assert_eq!(manifest(&f.out())["provider"], provider);
        }
    }
}

#[test]
fn legacy_manifest_without_metadata_regenerates_without_force() {
    for provider in PROVIDERS {
        let f = Fixture::new();
        ok(f.generate(provider, &["db"], &[]));
        let path = f.out().join(".dodeploy-manifest.json");
        let value = manifest(&f.out());
        fs::write(
            &path,
            json!({"schemaVersion": 1, "files": value["files"]}).to_string(),
        )
        .unwrap();
        ok(f.generate(provider, &["analytics", "db"], &[]));
        let actual = read_passwords(&f.out());
        assert_eq!(actual["db"], "var.db_password");
        assert_eq!(actual["analytics"], "var.analytics_admin_password");
    }
}

#[test]
fn every_provider_switch_requires_explicit_approval() {
    for from in PROVIDERS {
        for to in PROVIDERS {
            if from == to {
                continue;
            }
            for legacy in [false, true] {
                let f = Fixture::new();
                ok(f.generate(from, &["db"], &[]));
                fs::write(f.out().join("terraform.tfstate"), "synthetic state").unwrap();
                fs::write(f.out().join(".terraform.lock.hcl"), "lock").unwrap();
                if legacy {
                    let path = f.out().join(".dodeploy-manifest.json");
                    let value = manifest(&f.out());
                    fs::write(
                        path,
                        json!({"schemaVersion": 1, "files": value["files"]}).to_string(),
                    )
                    .unwrap();
                }
                let before = snapshot(&f.out());
                for extra in [&[][..], &["--force"][..]] {
                    let (status, result) = f.generate(to, &["db"], extra);
                    assert_eq!(status, 1, "{from} -> {to}: {result}");
                    assert!(
                        result.to_string().contains("--allow-provider-change"),
                        "{result}"
                    );
                    assert_eq!(snapshot(&f.out()), before);
                }

                let preview = ok(f.generate(to, &["db"], &["--preview"]));
                assert!(
                    preview["deferred"]
                        .to_string()
                        .contains("--allow-provider-change")
                );
                assert_eq!(snapshot(&f.out()), before);

                let separate = f.temp.path().join("separate");
                ok(f.generate_at(to, &["db"], &separate, &[]));
                assert_eq!(manifest(&separate)["provider"], to);

                let approved = ok(f.generate(to, &["db"], &["--allow-provider-change"]));
                assert_eq!(manifest(&f.out())["provider"], to);
                assert!(approved.to_string().contains("separate Terraform state"));
                assert_eq!(
                    fs::read_to_string(f.out().join("terraform.tfstate")).unwrap(),
                    "synthetic state"
                );
            }
        }
    }
}

#[test]
fn manifest_records_deployment_metadata() {
    for (provider, region) in [
        ("aws", "us-east-1"),
        ("gcp", "us-central1"),
        ("azure", "eastus"),
    ] {
        let f = Fixture::new();
        ok(f.generate(provider, &["db"], &[]));
        let value = manifest(&f.out());
        assert_eq!(value["schemaVersion"], 1);
        assert_eq!(value["provider"], provider);
        assert_eq!(value["budget"], "balanced");
        assert_eq!(value["region"], region);
        assert_eq!(value["generatorVersion"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            value["passwordVariables"]["database:db"],
            json!({"datastore": "db", "family": "database", "variable": "db_password"})
        );
    }
}

fn regions(provider: &str) -> (&'static str, &'static str) {
    match provider {
        "aws" => ("eu-west-1", "us-east-1"),
        "gcp" => ("europe-west1", "us-central1"),
        "azure" => ("westeurope", "eastus"),
        _ => unreachable!(),
    }
}

#[test]
fn spec_provider_overrides_reset_regions_and_validate_targets() {
    for from in PROVIDERS {
        for to in PROVIDERS {
            if from == to {
                continue;
            }
            let f = Fixture::new();
            let spec = json!({
                "meta": {"name": "demo", "provider": from, "region": regions(from).0},
                "compute": [{"name": "web", "source": "compose", "kind": "worker", "image": "ghcr.io/example/web:1.0"}]
            });
            let result = ok(f.spec(spec.clone(), &["--provider", to]));
            assert_eq!(manifest(&f.out())["region"], regions(to).1);
            assert!(
                result["diagnostics"].to_string().contains(regions(from).0),
                "{result}"
            );

            ok(f.spec(spec.clone(), &["--provider", to, "--region", regions(to).0]));
            assert_eq!(manifest(&f.out())["region"], regions(to).0);

            if to != "aws" {
                for target in ["fargate", "ec2", "apprunner"] {
                    let mut invalid = spec.clone();
                    invalid["compute"][0]["target"] = json!(target);
                    let before = snapshot(&f.out());
                    let (status, result) = f.spec(invalid, &["--provider", to]);
                    assert_eq!(status, 1, "{result}");
                    assert!(result.to_string().contains("compute.0.target"), "{result}");
                    assert_eq!(snapshot(&f.out()), before);
                }
            }
        }
    }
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

#[test]
fn mcp_and_ndjson_enforce_provider_protection() {
    for (from, to) in [("aws", "gcp"), ("gcp", "azure"), ("azure", "aws")] {
        let f = Fixture::new();
        ok(f.generate(from, &["db"], &[]));
        let before = snapshot(&f.out());
        let spec = json!({
            "meta": {"name": "demo", "provider": from, "region": regions(from).0},
            "datastores": [{"name": "db", "engine": "postgres", "detected": true}]
        });
        let result = mcp(json!({"spec": spec, "provider": to, "out": f.out(), "force": true}));
        assert_eq!(result["status"], "error", "{result}");
        assert_eq!(snapshot(&f.out()), before);

        let input = f.temp.path().join("spec.json");
        fs::write(&input, spec.to_string()).unwrap();
        let out = f.out();
        let (status, result) = run(
            &[
                "generate",
                "--spec",
                input.to_str().unwrap(),
                "--provider",
                to,
                "--protocol",
                "ndjson",
                "--out",
                out.to_str().unwrap(),
            ],
            &[],
        );
        assert_eq!(status, 1, "{result}");
        assert_eq!(snapshot(&f.out()), before);

        let result = mcp(json!({
            "spec": spec,
            "provider": to,
            "region": regions(to).0,
            "out": f.out(),
            "allowProviderChange": true
        }));
        assert_ne!(result["status"], "error", "{result}");
        assert_eq!(manifest(&f.out())["provider"], to);
        assert_eq!(manifest(&f.out())["region"], regions(to).0);
    }
}
