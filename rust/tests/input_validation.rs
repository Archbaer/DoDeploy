use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const PROVIDERS: [&str; 3] = ["aws", "gcp", "azure"];

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn write(&self, name: &str, content: &str) -> String {
        let path = self.dir.path().join(name);
        fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_string()
    }

    fn run(&self, provider: &str, input: &Value, spec: bool) -> (i32, Value) {
        self.run_env(provider, input, spec, &[], true)
    }

    fn run_env(
        &self,
        provider: &str,
        input: &Value,
        spec: bool,
        env: &[(&str, &str)],
        preview: bool,
    ) -> (i32, Value) {
        let path = self.write(
            if spec { "spec.json" } else { "compose.yaml" },
            &input.to_string(),
        );
        let out = self.dir.path().join(format!("out-{provider}"));
        let mut command = Command::new(env!("CARGO_BIN_EXE_dodeploy"));
        command.arg("generate");
        if spec {
            command.args(["--spec", &path]);
        } else {
            command.arg(&path);
        }
        command.args([
            "--provider",
            provider,
            "--no-interview",
            "--json",
            "--out",
            out.to_str().unwrap(),
        ]);
        if preview {
            command.arg("--preview");
        }
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().unwrap();
        let result = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!(
                "invalid output: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), result)
    }

    fn ok(&self, provider: &str, input: &Value, spec: bool) -> Value {
        let (code, result) = self.run(provider, input, spec);
        assert_eq!(code, 0, "{provider}: {input}\n{result}");
        result
    }

    fn fails(&self, provider: &str, input: &Value, spec: bool, expected: &str) {
        let out = self.dir.path().join(format!("out-{provider}"));
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("existing.tf"), "existing output").unwrap();
        let (code, result) = self.run_env(provider, input, spec, &[], false);
        assert_ne!(
            code, 0,
            "{provider}: expected failure for {input}\n{result}"
        );
        assert!(
            result.to_string().contains(expected),
            "{provider}: expected {expected:?} for {input}\n{result}"
        );
        assert_eq!(
            fs::read_to_string(out.join("existing.tf")).unwrap(),
            "existing output"
        );
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    }

    fn mcp(&self, method: &str, params: Value) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dodeploy"))
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let output = child.wait_with_output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn service(extra: Value) -> Value {
    let mut value = json!({"image": "ghcr.io/example/api:1"});
    for (key, item) in extra.as_object().unwrap() {
        value[key] = item.clone();
    }
    value
}

fn compose(extra: Value) -> Value {
    json!({"name": "demo", "services": {"api": service(extra)}})
}

fn unit(name: &str, extra: Value) -> Value {
    let mut value = json!({
        "name": name, "source": "compose", "kind": "web",
        "image": "ghcr.io/example/api:1",
        "ports": [{"container": 3000}]
    });
    for (key, item) in extra.as_object().unwrap() {
        value[key] = item.clone();
    }
    value
}

fn spec(units: Vec<Value>) -> Value {
    json!({"meta": {"name": "demo"}, "compute": units})
}

fn files(result: &Value) -> String {
    result["preview"]
        .as_object()
        .unwrap_or_else(|| panic!("expected preview: {result}"))
        .values()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

fn deferred(result: &Value) -> String {
    result["deferred"].to_string()
}

fn normalized(fixture: &Fixture, input: &Value) -> dodeploy::compose::Normalized {
    let path = fixture.write("normalize.yaml", &input.to_string());
    dodeploy::compose::normalize_source_at(std::path::Path::new(&path), &input.to_string())
        .unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn interpolates_defaults_environment_files_and_escaped_dollars() {
    let f = Fixture::new();
    f.write(
        ".env",
        "DD_TEST_MODE=from-file\nDD_TEST_EMPTY=\nDD_TEST_NESTED=${DD_TEST_MODE}-nested\nDD_TEST_PRIORITY=file\n",
    );
    f.write(
        "service.env",
        "FROM_FILE=first\nFILE_REFERENCE=${FROM_FILE}-second\nFILE_LITERAL='${DD_TEST_MODE}'\n",
    );
    let input = json!({
        "name": "demo",
        "x-unused": {"value": "${DD_TEST_UNUSED}"},
        "services": {
            "api": service(json!({
                "ports": [{"target": "${DD_TEST_PORT:-3000}", "published": "${DD_TEST_PUBLISHED:-8080}"}],
                "env_file": "service.env",
                "environment": {
                    "MODE": "${DD_TEST_MODE}",
                    "PRIORITY": "$DD_TEST_PRIORITY",
                    "DEFAULT_EMPTY": "${DD_TEST_EMPTY:-fallback}",
                    "PRESERVE_EMPTY": "${DD_TEST_EMPTY-fallback}",
                    "NESTED": "${DD_TEST_MISSING:-${DD_TEST_NESTED}}",
                    "ALTERNATIVE": "${DD_TEST_MODE:+enabled}",
                    "ABSENT_ALTERNATIVE": "${DD_TEST_MISSING:+enabled}",
                    "ORDERS_ENDPOINT": "http://${DD_TEST_ORDERS:-orders}:4001",
                    "DD_TEST_MODE": null
                },
                "command": ["sh", "-c", "echo $$HOME"]
            })),
            "orders": {"image": "ghcr.io/example/orders:1", "expose": ["4001"]}
        }
    });
    let n = normalized(&f, &input);
    let api = &n.ir.compute[0];
    let expected: BTreeMap<&str, &str> = [
        ("MODE", "from-file"),
        ("PRIORITY", "file"),
        ("DEFAULT_EMPTY", "fallback"),
        ("PRESERVE_EMPTY", ""),
        ("NESTED", "from-file-nested"),
        ("ALTERNATIVE", "enabled"),
        ("ABSENT_ALTERNATIVE", ""),
        ("ORDERS_ENDPOINT", "http://orders:4001"),
        ("DD_TEST_MODE", "from-file"),
        ("FILE_REFERENCE", "first-second"),
        ("FILE_LITERAL", "${DD_TEST_MODE}"),
    ]
    .into_iter()
    .collect();
    for (key, value) in expected {
        assert_eq!(api.env.get(key).map(String::as_str), Some(value), "{key}");
    }
    assert_eq!(api.command.as_ref().unwrap()[2], "echo $HOME");
    assert_eq!(api.ports[0].container, 3000);
    assert!(api.depends_on.contains(&"orders".to_string()));
    assert!(n.diagnostics.is_empty(), "{:?}", n.diagnostics);

    for provider in PROVIDERS {
        let (code, result) = f.run_env(
            provider,
            &input,
            false,
            &[("DD_TEST_PRIORITY", "from-process")],
            true,
        );
        assert_eq!(code, 0, "{provider}: {result}");
        let output = files(&result);
        assert!(output.contains("from-process"), "{provider}: {output}");
        assert!(output.contains("from-file-nested"), "{provider}: {output}");
        assert!(!output.contains("DD_TEST_ORDERS"), "{provider}: {output}");
    }
}

#[test]
fn unresolved_and_sensitive_interpolation_is_reported_safely() {
    let f = Fixture::new();
    f.write(
        ".env",
        "DD_TEST_PASSWORD=SyntheticInterpolatedCredential\nDD_TEST_ALIAS=${DD_TEST_PASSWORD}\n",
    );
    for provider in PROVIDERS {
        let input = compose(json!({
            "environment": {
                "UNRESOLVED": "${DD_TEST_MISSING}",
                "CUSTOM_VALUE": "${DD_TEST_ALIAS}",
                "MALFORMED": "${DD_TEST_BROKEN"
            }
        }));
        let result = f.ok(provider, &input, false);
        let pending = deferred(&result);
        assert!(pending.contains("DD_TEST_MISSING"), "{provider}: {result}");
        assert!(
            pending.contains("unresolved Compose interpolation expression"),
            "{provider}: {result}"
        );
        assert!(
            !result
                .to_string()
                .contains("SyntheticInterpolatedCredential"),
            "{provider}: {result}"
        );

        let required = compose(json!({
            "environment": {"MODE": "${DD_TEST_MISSING:?SyntheticInterpolatedCredential}"}
        }));
        f.fails(
            provider,
            &required,
            false,
            "required Compose variable DD_TEST_MISSING",
        );
        let (_, error) = f.run(provider, &required, false);
        assert!(
            !error
                .to_string()
                .contains("SyntheticInterpolatedCredential")
        );

        let command = compose(json!({"command": ["server", "${DD_TEST_PASSWORD}"]}));
        f.fails(provider, &command, false, "interpolates a credential");
        let (_, error) = f.run(provider, &command, false);
        assert!(
            !error
                .to_string()
                .contains("SyntheticInterpolatedCredential")
        );

        // JSON specs contain literal values and are not interpolated.
        let literal = spec(vec![unit(
            "api",
            json!({"env": {"LITERAL": "${DD_TEST_MISSING:-value}"}}),
        )]);
        let result = f.ok(provider, &literal, true);
        assert!(
            files(&result).contains("DD_TEST_MISSING"),
            "{provider}: {result}"
        );
    }
}

#[test]
fn resolves_network_aliases_and_defers_ambiguous_aliases() {
    let f = Fixture::new();
    let input = json!({
        "name": "demo",
        "services": {
            "web": service(json!({
                "environment": {
                    "ORDERS_ENDPOINT": "http://checkout:4001/path/checkout",
                    "PRIMARY_HOST": "primary-db",
                    "ORDERS_ADDRESS": "checkout:4001",
                    "LABEL": "checkout"
                },
                "command": ["curl", "http://checkout:4001/health"]
            })),
            "orders": {
                "image": "ghcr.io/example/orders:1",
                "expose": ["4001"],
                "networks": {"backend": {"aliases": ["checkout"]}}
            },
            "db": {
                "image": "postgres:16",
                "networks": {"backend": {"aliases": ["primary-db"]}}
            }
        },
        "networks": {"backend": {}}
    });
    let n = normalized(&f, &input);
    let web = n.ir.compute.iter().find(|u| u.name == "web").unwrap();
    assert_eq!(
        web.env["ORDERS_ENDPOINT"],
        "http://orders:4001/path/checkout"
    );
    assert_eq!(web.env["PRIMARY_HOST"], "db");
    assert_eq!(web.env["ORDERS_ADDRESS"], "orders:4001");
    assert_eq!(web.env["LABEL"], "checkout");
    assert_eq!(
        web.command.as_ref().unwrap()[1],
        "http://orders:4001/health"
    );
    assert!(web.depends_on.contains(&"orders".to_string()));

    for provider in PROVIDERS {
        let result = f.ok(provider, &input, false);
        let output = files(&result);
        assert!(!output.contains("http://checkout"), "{provider}: {output}");
        assert!(!output.contains("primary-db"), "{provider}: {output}");

        let mut ambiguous = input.clone();
        ambiguous["services"]["other"] = json!({
            "image": "ghcr.io/example/other:1",
            "networks": {"backend": {"aliases": ["checkout"]}}
        });
        let result = f.ok(provider, &ambiguous, false);
        assert!(
            deferred(&result).contains("ambiguous network alias"),
            "{provider}: {result}"
        );

        let mut conflict = input.clone();
        conflict["services"]["checkout"] = json!({"image": "ghcr.io/example/checkout:1"});
        let result = f.ok(provider, &conflict, false);
        assert!(
            deferred(&result).contains("ambiguous network alias"),
            "{provider}: {result}"
        );
    }
}

#[test]
fn validates_dependencies_security_groups_and_external_services() {
    let f = Fixture::new();
    for provider in PROVIDERS {
        let missing = compose(json!({"depends_on": ["cache"]}));
        f.fails(provider, &missing, false, "cache");

        let mut external = missing.clone();
        external["x-dodeploy-external-services"] = json!(["cache"]);
        external["services"]["api"]["environment"] = json!({"CACHE_HOST": "cache"});
        let result = f.ok(provider, &external, false);
        assert!(
            !deferred(&result).contains("unresolved internal connection"),
            "{provider}: {result}"
        );

        let mut linked = missing.clone();
        linked["services"]["api"]["external_links"] = json!(["cache"]);
        f.ok(provider, &linked, false);

        let mut s = spec(vec![unit("api", json!({"dependsOn": ["cache"]}))]);
        f.fails(provider, &s, true, "dependsOn.0");
        s["externalServices"] = json!(["cache"]);
        f.ok(provider, &s, true);

        let mut rules = spec(vec![unit("api", json!({}))]);
        rules["network"] = json!({
            "vpcCidr": "10.0.0.0/16",
            "availabilityZones": 2,
            "publicIngress": false,
            "loadBalancer": "none",
            "serviceDiscovery": false,
            "securityGroupRules": [{"from": "api", "to": "missing", "port": 443}]
        });
        f.fails(provider, &rules, true, "securityGroupRules.0.to");
        rules["network"]["securityGroupRules"][0]["from"] = json!("unknown");
        rules["network"]["securityGroupRules"][0]["to"] = json!("api");
        f.fails(provider, &rules, true, "securityGroupRules.0.from");
        rules["externalServices"] = json!(["unknown"]);
        f.ok(provider, &rules, true);
    }
}

#[test]
fn unresolved_internal_connections_are_manual_requirements() {
    let f = Fixture::new();
    let env = json!({
        "DATABASE_URL": "postgres://user:SyntheticPassword@db:5432/postgres",
        "ORDERS_URL": "http://orders:3000",
        "ORDERS_ADDRESS": "orders:3000",
        "MISSING_ENDPOINT": "http://removed:8080",
        "CALLBACK": "https://external.example.com/callback?next=http://orders:3000",
        "ORDERS_ABSOLUTE": "http://orders.:3000",
        "EXTERNAL_ENDPOINT": "https://example.com",
    });
    let c = json!({
        "name": "demo",
        "services": {
            "api": service(json!({"environment": env, "depends_on": ["db", "orders"]})),
            "orders": {"image": "ghcr.io/example/orders:1", "expose": ["3000"]},
            "db": {"image": "postgres:16"}
        }
    });
    let mut s = spec(vec![
        unit("api", json!({"env": env, "dependsOn": ["db", "orders"]})),
        unit("orders", json!({})),
    ]);
    s["datastores"] =
        json!([{"name": "db", "engine": "postgres", "version": "16", "detected": true}]);

    for provider in PROVIDERS {
        for (input, is_spec) in [(&c, false), (&s, true)] {
            let result = f.ok(provider, input, is_spec);
            let pending = deferred(&result);
            for key in ["MISSING_ENDPOINT", "CALLBACK", "ORDERS_ABSOLUTE"] {
                assert!(pending.contains(key), "{provider} {key}: {result}");
            }
            // Supported connection variables are now generated automatically.
            let preview = result["preview"].to_string();
            for key in ["ORDERS_ADDRESS", "DATABASE_URL", "ORDERS_URL"] {
                assert!(preview.contains(key), "{provider} {key}: {result}");
                assert!(!pending.contains(key), "{provider} {key}: {result}");
            }
            assert!(!preview.contains("\"orders:3000\""), "{provider}: {result}");
            assert!(
                !preview.contains("\"http://orders:3000\""),
                "{provider}: {result}"
            );
            assert!(
                !pending.contains("EXTERNAL_ENDPOINT"),
                "{provider}: {result}"
            );
            assert!(!result.to_string().contains("SyntheticPassword"));
        }

        let resolved = json!({
            "name": "demo",
            "services": {
                "api": service(json!({
                    "environment": {
                        "DATABASE_DSN": "postgres://db:5432/postgres",
                        "ORDERS_ENDPOINT": "http://orders:3000"
                    },
                    "depends_on": ["db", "orders"]
                })),
                "orders": {"image": "ghcr.io/example/orders:1", "expose": ["3000"]},
                "db": {"image": "postgres:16"}
            }
        });
        let result = f.ok(provider, &resolved, false);
        let pending = deferred(&result);
        assert!(
            !pending.contains("unresolved internal connection"),
            "{provider}: {result}"
        );
    }
}

#[test]
fn rejects_unknown_mcp_arguments_before_writing() {
    let f = Fixture::new();
    let listed = f.mcp("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 4);
    for tool in tools {
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
    }
    let generate = tools
        .iter()
        .find(|tool| tool["name"] == "dodeploy_generate")
        .unwrap();
    let schema = &generate["inputSchema"]["properties"]["spec"];
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["properties"]["compute"]["items"]["additionalProperties"],
        false
    );
    assert_eq!(
        schema["properties"]["compute"]["items"]["properties"]["env"]["additionalProperties"]["type"],
        "string"
    );

    let path = f.write("compose.yaml", &compose(json!({})).to_string());
    for provider in PROVIDERS {
        let out = f.dir.path().join(format!("mcp-{provider}"));
        let response = f.mcp(
            "tools/call",
            json!({
                "name": "dodeploy_generate",
                "arguments": {
                    "path": path, "provider": provider,
                    "out": out.to_str().unwrap(), "preveiw": true
                }
            }),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(response.to_string().contains("preview"), "{response}");
        assert!(!out.exists());

        let mut invalid = spec(vec![unit("api", json!({}))]);
        invalid["compute"][0]["secret"] = json!(["CUSTOM"]);
        let response = f.mcp(
            "tools/call",
            json!({
                "name": "dodeploy_generate",
                "arguments": {
                    "spec": invalid, "provider": provider,
                    "out": out.to_str().unwrap()
                }
            }),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(
            response.to_string().contains("compute.0.secret"),
            "{response}"
        );
        assert!(!out.exists());

        let response = f.mcp(
            "tools/call",
            json!({
                "name": "dodeploy_generate",
                "arguments": {"path": path, "provider": provider, "preview": true}
            }),
        );
        assert_ne!(response["result"]["isError"], true, "{response}");
    }
    for tool in [
        "dodeploy_capabilities",
        "dodeploy_analyze",
        "dodeploy_doctor",
    ] {
        let response = f.mcp(
            "tools/call",
            json!({"name": tool, "arguments": {"unexpected": true}}),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(response.to_string().contains("unexpected"), "{response}");
    }
}

#[test]
fn rejects_malformed_compose_values_and_preserves_output() {
    let f = Fixture::new();
    let cases = [
        (json!({"ports": ["not-a-port"]}), "invalid port"),
        (json!({"ports": ["abc:80"]}), "invalid port"),
        (json!({"ports": ["80/invalid"]}), "invalid port"),
        (json!({"ports": ["90-80"]}), "invalid port"),
        (json!({"expose": ["0"]}), "ports.0"),
        (
            json!({"ports": [{"target": 80, "published": "bad"}]}),
            "invalid port",
        ),
        (
            json!({"deploy": {"resources": {"limits": {"memory": "lots"}}}}),
            "memory limit",
        ),
        (
            json!({"deploy": {"resources": {"limits": {"cpus": "lots"}}}}),
            "cpu",
        ),
        (
            json!({"healthcheck": {"test": ["CMD", "true"], "interval": "soon"}}),
            "healthcheck interval",
        ),
        (
            json!({"healthcheck": {"test": ["CMD", "true"], "timeout": "-1s"}}),
            "healthcheck timeout",
        ),
        (
            json!({"healthcheck": {"test": ["CMD"]}}),
            "healthcheck test",
        ),
        (
            json!({"healthcheck": {"test": ["CMD", "true"], "start_period": "bad"}}),
            "start_period",
        ),
        (
            json!({"environment": {"BAD KEY\n": "value"}}),
            "invalid environment variable name",
        ),
        (
            json!({"environment": ["=value"]}),
            "invalid environment variable name",
        ),
    ];
    for provider in PROVIDERS {
        for (extra, expected) in &cases {
            f.fails(provider, &compose(extra.clone()), false, expected);
        }
        let database = json!({
            "services": {
                "db": {
                    "image": "postgres:16",
                    "deploy": {"resources": {"limits": {"memory": "invalid"}}}
                }
            }
        });
        f.fails(provider, &database, false, "memory limit");

        let invalid_spec = spec(vec![unit("api", json!({"env": {"BAD KEY\n": "value"}}))]);
        f.fails(
            provider,
            &invalid_spec,
            true,
            "invalid environment variable name",
        );

        let valid = compose(json!({
            "ports": [
                "8080:80",
                "127.0.0.1:8081:81/tcp",
                "[::1]:8082:82",
                "127.0.0.1::83",
                {"target": 84, "published": 8084}
            ],
            "deploy": {"resources": {"limits": {"memory": "512M", "cpus": "0.5"}}},
            "healthcheck": {
                "test": ["CMD", "true"], "interval": "1m30s",
                "timeout": "5s", "retries": 3
            },
            "environment": {"VALID_NAME": "value"}
        }));
        f.ok(provider, &valid, false);
    }
}

#[test]
fn malformed_configuration_diagnostics_omit_input_values() {
    let f = Fixture::new();
    let value = "SyntheticInvalidConfiguration";
    let cases = [
        json!({"ports": [format!("{value}:abc")]}),
        json!({"deploy": {"resources": {"limits": {"memory": value}}}}),
        json!({"healthcheck": {"test": ["CMD", "true"], "interval": value}}),
        json!({"healthcheck": {"test": ["CMD", "true"], "timeout": value}}),
    ];
    for provider in PROVIDERS {
        for extra in &cases {
            let input = compose(extra.clone());
            f.fails(provider, &input, false, "value omitted");
            let (code, result) = f.run(provider, &input, false);
            assert_ne!(code, 0);
            assert!(!result.to_string().contains(value), "{provider}: {result}");
        }
        let input = compose(json!({"ports": [format!("{value}-other"), format!("{value}/sctp")]}));
        let (_, result) = f.run(provider, &input, false);
        assert!(!result.to_string().contains(value), "{provider}: {result}");
    }
}

#[test]
fn warns_about_unsupported_fields_and_validates_regions() {
    let f = Fixture::new();
    let input = json!({
        "name": "demo",
        "x-common": {"value": 1},
        "include": ["other.yaml"],
        "services": {
            "api": service(json!({
                "enviroment": {"A": "private-value"},
                "restart": "always",
                "x-custom": true
            }))
        }
    });
    for provider in PROVIDERS {
        let result = f.ok(provider, &input, false);
        let diagnostics = result["diagnostics"].to_string();
        for field in ["enviroment", "environment", "restart", "include"] {
            assert!(diagnostics.contains(field), "{provider}: {result}");
        }
        assert!(!diagnostics.contains("x-common"), "{result}");
        assert!(!diagnostics.contains("x-custom"), "{result}");
        assert!(!diagnostics.contains("private-value"), "{result}");

        let mut s = spec(vec![unit("api", json!({}))]);
        s["meta"]["provider"] = json!(provider);
        s["meta"]["region"] = json!("not-a-region");
        f.fails(provider, &s, true, "meta.region");

        let valid: &[&str] = match provider {
            "aws" => &["us-east-1", "eu-west-1", "us-gov-west-1"],
            "gcp" => &["us-central1", "europe-west1", "northamerica-northeast1"],
            _ => &["eastus", "westeurope", "eastus2"],
        };
        for region in valid {
            s["meta"]["region"] = json!(region);
            f.ok(provider, &s, true);
        }
        let wrong = if provider == "azure" {
            "eu-west-1"
        } else {
            "eastus"
        };
        s["meta"]["region"] = json!(wrong);
        f.fails(provider, &s, true, "meta.region");
    }
}

#[test]
fn validates_image_digests_and_warns_about_digest_only_databases() {
    let f = Fixture::new();
    let digest = format!("sha256:{}", "a".repeat(64));
    for provider in PROVIDERS {
        for image in [
            "ghcr.io/example/shop@sha256:bad",
            "ghcr.io/example/shop@",
            "ghcr.io/example/shop@md5:abcd",
        ] {
            f.fails(
                provider,
                &compose(json!({"image": image})),
                false,
                "invalid image digest",
            );
            f.fails(
                provider,
                &spec(vec![unit("api", json!({"image": image}))]),
                true,
                "invalid image digest",
            );
        }
        let database = |image: String| {
            json!({"services": {
                "api": service(json!({"image": format!("localhost:5000/shop:1@{digest}")})),
                "db": {"image": image}
            }})
        };
        let result = f.ok(provider, &database(format!("postgres@{digest}")), false);
        assert!(
            result["diagnostics"]
                .to_string()
                .contains("does not specify a database version"),
            "{provider}: {result}"
        );
        let result = f.ok(provider, &database(format!("postgres:16@{digest}")), false);
        assert!(
            !result["diagnostics"]
                .to_string()
                .contains("does not specify a database version"),
            "{provider}: {result}"
        );
        f.fails(
            provider,
            &database("postgres@sha256:bad".to_string()),
            false,
            "invalid image digest",
        );
    }
}

#[test]
fn reports_startup_cycles_and_allows_runtime_cycles() {
    let f = Fixture::new();
    let startup = json!({"services": {
        "a": service(json!({"depends_on": ["b"]})),
        "b": service(json!({"depends_on": ["a"]}))
    }});
    let runtime = json!({"services": {
        "a": service(json!({"expose": ["3000"], "environment": {"B_ENDPOINT": "http://b:3000"}})),
        "b": service(json!({"expose": ["3000"], "environment": {"A_ENDPOINT": "http://a:3000"}}))
    }});
    let startup_spec = spec(vec![
        unit("a", json!({"dependsOn": ["b"]})),
        unit("b", json!({"dependsOn": ["a"]})),
    ]);
    let runtime_spec = serde_json::to_value(normalized(&f, &runtime).ir).unwrap();

    for provider in PROVIDERS {
        f.fails(provider, &startup, false, "startup dependency cycle");
        let result = f.ok(provider, &runtime, false);
        assert!(!result.to_string().contains("startup dependency cycle"));

        let result = f.ok(provider, &startup_spec, true);
        assert!(
            result["diagnostics"]
                .to_string()
                .contains("startup dependency cycle"),
            "{provider}: {result}"
        );
        let result = f.ok(provider, &runtime_spec, true);
        assert!(!result.to_string().contains("startup dependency cycle"));
    }
}
