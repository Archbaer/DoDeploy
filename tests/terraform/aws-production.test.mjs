import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { verifyTerraform } from "../helpers/terraform.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const rustBin = process.env.DODEPLOY_RUST_BIN ?? join(root, "rust/target/release/dodeploy");
const selected = (process.env.DODEPLOY_TEST_PROVIDER ?? "").trim();
const enabled = !selected || selected === "aws";

const spec = {
  meta: { name: "My_Shop", provider: "aws", budget: "production" },
  compute: [
    {
      name: "api_v1",
      source: "compose",
      kind: "web",
      image: `team/api@sha256:${"a".repeat(64)}`,
      buildContext: ".",
      ports: [{ container: 80, host: 8080, public: true }],
      env: {
        DATABASE_DSN: "postgres://db2:5432/second",
        REDIS_DSN: "redis://cache2:6379/1",
        DB_HOST: "db2",
        DB_PORT: "5432",
        PEER_HOST: "worker_x",
        PEER_PORT: "3000",
        LIST: "http://worker_x:3000,http://worker_x:3000/other",
      },
      secrets: ["DATABASE_DSN", "REDIS_DSN"],
      dependsOn: ["db2", "cache2", "mongo"],
    },
    {
      name: "worker_x",
      source: "compose",
      kind: "worker",
      image: "nginx:1",
      ports: [{ container: 3000 }],
    },
    {
      name: "box",
      source: "compose",
      kind: "worker",
      target: "ec2",
      buildContext: ".",
      image: "box:local",
      env: { DB_HOST: "db1", DB_PORT: "3306" },
    },
    {
      name: "runner",
      source: "compose",
      kind: "web",
      target: "apprunner",
      image: "public.ecr.aws/x/web:v1",
      ports: [{ container: 8080, host: 8081, public: true }],
    },
  ],
  datastores: [
    { name: "db1", engine: "mysql", detected: true },
    { name: "db2", engine: "postgres", detected: true },
    { name: "cache1", engine: "redis", detected: true },
    { name: "cache2", engine: "redis", detected: true },
    { name: "mongo", engine: "mongodb", detected: true },
  ],
  datastoreContracts: [{ name: "db2", database: "second" }],
  network: {
    vpcCidr: "10.0.0.0/16",
    availabilityZones: 2,
    publicIngress: true,
    loadBalancer: "application",
    serviceDiscovery: true,
    securityGroupRules: [],
  },
};

describe.skipIf(!enabled)("AWS production Terraform", () => {
  const temp = mkdtempSync(join(tmpdir(), "dodeploy-aws-production-"));
  const out = join(temp, "out");
  afterAll(() => rmSync(temp, { recursive: true, force: true }));

  it("plans encrypted, redundant services across compute targets", () => {
    const input = join(temp, "spec.json");
    writeFileSync(input, JSON.stringify(spec));
    const result = spawnSync(
      rustBin,
      ["generate", "--spec", input, "--provider", "aws", "--out", out, "--json"],
      { cwd: root, encoding: "utf8", timeout: 60_000 },
    );
    if (result.error) throw result.error;
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);

    const check = verifyTerraform(out, { provider: "aws", strict: true });
    expect(check.mockPlan.passed).toBe(true);

    const varsPath = join(out, "catalog.auto.tfvars.json");
    const vars = JSON.parse(readFileSync(varsPath, "utf8"));
    delete vars.project_name;
    writeFileSync(varsPath, JSON.stringify(vars));

    const mock = readFileSync(join(out, "catalog.tftest.hcl"), "utf8").split(
      'run "catalog_mock_plan"',
    )[0];
    writeFileSync(
      join(out, "catalog.tftest.hcl"),
      `${mock}
run "production_defaults" {
  command = plan

  assert {
    condition     = aws_db_instance.db1.storage_encrypted && aws_db_instance.db2.storage_encrypted && aws_docdb_cluster.mongo.storage_encrypted
    error_message = "Databases must use encrypted storage."
  }
  assert {
    condition     = aws_ecs_service.api-v1.desired_count == 2 && aws_ecs_service.api-v1.name == "my-shop-prod-api-v1"
    error_message = "Production services must run two tasks and use the prod environment."
  }
  assert {
    condition     = length(aws_nat_gateway.secondary) == 1 && aws_apprunner_auto_scaling_configuration_version.main.min_size == 2
    error_message = "Production must provide redundant NAT and App Runner instances."
  }
  assert {
    condition     = length(aws_lb_listener.api-v1_8080_https) == 1
    error_message = "Production must serve HTTPS."
  }
}

run "renamed_project" {
  command = plan
  variables {
    project_name = "123 New_Name"
    nat_gateway_per_az = false
  }
  assert {
    condition     = aws_ecs_service.api-v1.name == "x-123-new-name-prod-api-v1" && aws_service_discovery_private_dns_namespace.main.name == "x-123-new-name.local"
    error_message = "project_name must control resource names and service discovery."
  }
  assert {
    condition     = length(aws_nat_gateway.secondary) == 0
    error_message = "Disabling per-AZ NAT must leave one shared gateway."
  }
}

run "invalid_certificate" {
  command = plan
  variables {
    certificate_arn = ""
  }
  expect_failures = [var.certificate_arn]
}

run "invalid_password" {
  command = plan
  variables {
    db1_admin_password = "invalid/password"
  }
  expect_failures = [var.db1_admin_password]
}

run "reused_password" {
  command = plan
  variables {
    db1_admin_password   = "Synthetic-Reused-Password"
    db2_admin_password   = "Synthetic-Reused-Password"
  }
  expect_failures = [aws_db_instance.db2]
}
`,
    );
    const format = spawnSync("terraform", [`-chdir=${out}`, "fmt"], { encoding: "utf8" });
    expect(format.status, format.stderr).toBe(0);
    const plan = spawnSync("terraform", [`-chdir=${out}`, "test", "-no-color"], {
      encoding: "utf8",
      timeout: 180_000,
      env: { ...process.env, TF_IN_AUTOMATION: "1", TF_INPUT: "0" },
    });
    expect(plan.status, `${plan.stdout}\n${plan.stderr}`).toBe(0);
  });
});
