import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verifyTerraform } from "../helpers/terraform.mjs";
import { awsEc2IR } from "./legacy-fixtures.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const rustBin = process.env.DODEPLOY_RUST_BIN ?? join(root, "rust/target/release/dodeploy");
const selected = (process.env.DODEPLOY_TEST_PROVIDER ?? "").trim();
const providers = selected ? [selected] : ["aws", "gcp", "azure"];

function workspace() {
  const dir = mkdtempSync(join(tmpdir(), "dodeploy-production-"));
  return { dir, out: join(dir, "out") };
}

function generate(input, provider, out, extra = []) {
  const source = typeof input === "string" ? [input] : ["--spec", input.spec];
  const result = spawnSync(
    rustBin,
    [
      "generate",
      ...source,
      "--provider",
      provider,
      "--budget",
      "production",
      "--no-interview",
      "--out",
      out,
      "--json",
      ...extra,
    ],
    { cwd: root, encoding: "utf8", timeout: 60_000, maxBuffer: 20 * 1024 * 1024 },
  );
  if (result.error) throw result.error;
  return { status: result.status, payload: JSON.parse(result.stdout) };
}

function success(result) {
  expect(result.status, JSON.stringify(result.payload)).toBe(0);
  return result.payload;
}

function terraform(dir) {
  return readdirSync(dir)
    .filter((name) => name.endsWith(".tf"))
    .sort()
    .map((name) => readFileSync(join(dir, name), "utf8"))
    .join("\n");
}

function resources(dir, type) {
  const text = terraform(dir);
  return [...text.matchAll(/^resource\s+"([^"]+)"\s+"([^"]+)"\s*\{/gm)]
    .filter((match) => match[1] === type)
    .map((match) => `${match[1]}.${match[2]}`);
}

function writeCompose(dir, content) {
  const path = join(dir, "compose.yaml");
  writeFileSync(path, content);
  return path;
}

const databaseTypes = {
  aws: ["aws_db_instance"],
  azure: ["azurerm_postgresql_flexible_server", "azurerm_mysql_flexible_server"],
  gcp: ["google_sql_database_instance"],
};
const applicationTypes = {
  aws: "aws_ecs_service",
  azure: "azurerm_container_app",
  gcp: "google_cloud_run_v2_service",
};

describe("shared production generation checks", () => {
  for (const provider of providers) {
    it(`${provider}: plans production minishop and reports manual requirements`, () => {
      const { out } = workspace();
      const input = join(root, "tests/compose/fixtures/minishop.yaml");
      const result = generate(input, provider, out, ["--strict-production"]);
      expect(result.status).toBe(1);
      expect(result.payload.status).toBe("deferred");
      const deferred = result.payload.deferred.join("\n");
      expect(deferred).toContain('datastore "orders-db": command');
      expect(deferred).toContain("docker-entrypoint-initdb.d");
      expect(deferred).toContain('datastore "redis": command');
      expect(deferred).toContain("run database migrations");
      expect(deferred).not.toContain("requirepass");

      for (const service of ["proxy", "gateway", "orders", "inventory", "notifications"]) {
        expect(resources(out, applicationTypes[provider])).toContain(
          `${applicationTypes[provider]}.${service}`,
        );
      }
      expect(readFileSync(join(out, "data.tf"), "utf8")).toContain("orders-db");

      const assertions = [];
      const variables = {};
      if (provider === "aws") {
        variables.project_name = "minishop";
        variables.environment = "prod";
        variables.certificate_arn =
          "arn:aws:acm:us-east-1:123456789012:certificate/00000000-0000-0000-0000-000000000000";
        assertions.push(
          {
            condition:
              "aws_db_instance.orders-db.multi_az && aws_db_instance.orders-db.deletion_protection && aws_db_instance.orders-db.backup_retention_period == 30 && !aws_db_instance.orders-db.publicly_accessible",
            message: "Production RDS must be private, highly available, and protected.",
          },
          {
            condition:
              'aws_db_instance.orders-db.db_name == "orders" && aws_db_instance.orders-db.username == "orders" && aws_db_instance.orders-db.identifier == "minishop-prod-orders-db"',
            message: "Production RDS must preserve the database identity and environment.",
          },
          {
            condition:
              'length(aws_lb_listener.proxy_8080) == 0 && length(aws_lb_listener.proxy_8080_https) == 1 && aws_lb_listener.proxy_8080_https[0].protocol == "HTTPS"',
            message: "A supplied certificate must enable HTTPS and disable the HTTP listener.",
          },
          {
            condition:
              "aws_elasticache_replication_group.redis.transit_encryption_enabled && aws_elasticache_replication_group.redis.at_rest_encryption_enabled",
            message: "Production Redis must encrypt data in transit and at rest.",
          },
        );
        expect(resources(out, "aws_ecr_repository")).toHaveLength(5);
      } else if (provider === "azure") {
        variables.environment = "prod";
        assertions.push({
          condition:
            'azurerm_postgresql_flexible_server.orders-db.public_network_access_enabled == false && azurerm_postgresql_flexible_server.orders-db.backup_retention_days == 30 && azurerm_postgresql_flexible_server_database.orders-db.name == "orders"',
          message: "Production Azure PostgreSQL must remain private and retain backups.",
        });
      } else {
        assertions.push({
          condition:
            "google_sql_database_instance.orders-db.settings[0].ip_configuration[0].ipv4_enabled == false",
          message: "Cloud SQL must use private networking.",
        });
      }
      if (provider !== "gcp") {
        const outputs = readFileSync(join(out, "outputs.tf"), "utf8");
        const registry =
          provider === "aws"
            ? "aws_ecr_repository.proxy.repository_url"
            : "azurerm_container_registry.main.login_server";
        expect(outputs).toContain(registry);
      }
      expect(verifyTerraform(out, { provider, variables, assertions }).mockPlan.passed).toBe(true);
    });

    it(`${provider}: keeps multiple databases distinct and secrets out of Terraform`, () => {
      const { dir, out } = workspace();
      const input = writeCompose(
        dir,
        `name: multidb
services:
  orders:
    image: ghcr.io/example/orders:1.0
    environment:
      DATABASE_DSN: postgres://orders:SyntheticOrdersSecret@first-db:5432/orders
      API_TOKEN: SyntheticOrdersToken
    depends_on: [first-db]
  inventory:
    image: ghcr.io/example/inventory:1.0
    environment:
      DATABASE_DSN: postgres://inventory:SyntheticInventorySecret@second-db:5432/inventory
      API_TOKEN: SyntheticInventoryToken
    depends_on: [second-db]
  first-db:
    image: postgres:16
    environment:
      POSTGRES_USER: orders
      POSTGRES_DB: orders
  second-db:
    image: postgres:16
    environment:
      POSTGRES_USER: inventory
      POSTGRES_DB: inventory
`,
      );
      success(generate(input, provider, out));
      const databases = databaseTypes[provider].flatMap((type) => resources(out, type));
      expect(databases).toHaveLength(2);
      expect(databases.some((name) => name.endsWith(".first-db"))).toBe(true);
      expect(databases.some((name) => name.endsWith(".second-db"))).toBe(true);
      const text = terraform(out);
      for (const secret of [
        "SyntheticOrdersSecret",
        "SyntheticInventorySecret",
        "SyntheticOrdersToken",
        "SyntheticInventoryToken",
      ]) {
        expect(text).not.toContain(secret);
      }
      const manifest = JSON.parse(readFileSync(join(out, ".dodeploy-manifest.json"), "utf8"));
      expect(manifest.schemaVersion).toBe(1);
      expect(Object.keys(manifest.files).sort()).toEqual(
        readdirSync(out)
          .filter((name) => name.endsWith(".tf"))
          .sort(),
      );

      const assertions = [];
      if (provider === "aws") {
        assertions.push({
          condition:
            'aws_db_instance.first-db.db_name == "orders" && aws_db_instance.second-db.db_name == "inventory"',
          message: "Each database must retain its own initial database name.",
        });
      } else if (provider === "azure") {
        assertions.push({
          condition:
            'azurerm_postgresql_flexible_server_database.first-db.name == "orders" && azurerm_postgresql_flexible_server_database.second-db.name == "inventory"',
          message: "Each database must retain its own initial database name.",
        });
      }
      expect(verifyTerraform(out, { provider, assertions }).validation.passed).toBe(true);
    });

    it(`${provider}: rejects normalized name collisions and protects regenerated output`, () => {
      const { dir, out } = workspace();
      const initial = writeCompose(dir, "services:\n  api:\n    image: ghcr.io/example/api:1.0\n");
      success(generate(initial, provider, out));
      const original = readFileSync(join(out, "compute.tf"), "utf8");

      writeCompose(
        dir,
        "services:\n  api_v1:\n    image: nginx:1.27\n  api-v1:\n    image: nginx:1.27\n",
      );
      const collision = generate(initial, provider, out);
      expect(collision.status).toBe(1);
      expect(readFileSync(join(out, "compute.tf"), "utf8")).toBe(original);

      writeCompose(dir, "services:\n  api:\n    image: ghcr.io/example/api:2.0\n");
      success(generate(initial, provider, out));
      expect(readFileSync(join(out, "compute.tf"), "utf8")).toContain("ghcr.io/example/api:2.0");

      const edited = `${readFileSync(join(out, "compute.tf"), "utf8")}\n# operator edit\n`;
      writeFileSync(join(out, "compute.tf"), edited);
      const refused = generate(initial, provider, out);
      expect(refused.status).toBe(1);
      expect(refused.payload.diagnostics.some((item) => item.code === "output.write_failed")).toBe(
        true,
      );
      expect(readFileSync(join(out, "compute.tf"), "utf8")).toBe(edited);

      success(generate(initial, provider, out, ["--force"]));
      expect(readFileSync(join(out, "compute.tf"), "utf8")).not.toContain("# operator edit");
    });
  }

  if (providers.includes("aws")) {
    it("aws: removes obsolete EC2 configuration and validates the remaining Terraform", () => {
      const { dir, out } = workspace();
      const spec = join(dir, "spec.json");
      writeFileSync(spec, JSON.stringify(awsEc2IR));
      const rejected = generate({ spec }, "aws", out);
      expect(rejected.status).toBe(1);
      expect(
        rejected.payload.diagnostics.some((item) =>
          item.message.includes("production EC2 deployment cannot expose public ports directly"),
        ),
      ).toBe(true);
      expect(existsSync(join(out, "ec2.tf"))).toBe(false);

      const privateEc2 = structuredClone(awsEc2IR);
      for (const unit of privateEc2.compute) {
        for (const port of unit.ports) port.public = false;
      }
      writeFileSync(spec, JSON.stringify(privateEc2));
      success(generate({ spec }, "aws", out));
      expect(existsSync(join(out, "ec2.tf"))).toBe(true);
      writeFileSync(join(out, "custom.tf"), "# operator-owned configuration\n");

      const next = structuredClone(privateEc2);
      for (const unit of next.compute) unit.target = "fargate";
      writeFileSync(spec, JSON.stringify(next));
      success(generate({ spec }, "aws", out));
      expect(existsSync(join(out, "ec2.tf"))).toBe(false);
      expect(readFileSync(join(out, "custom.tf"), "utf8")).toBe("# operator-owned configuration\n");
      expect(verifyTerraform(out, { provider: "aws" }).validation.passed).toBe(true);
    });
  }
});
