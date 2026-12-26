import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verifyTerraform } from "../helpers/terraform.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const rustBin = process.env.DODEPLOY_RUST_BIN ?? join(root, "rust/target/release/dodeploy");
const selected = (process.env.DODEPLOY_TEST_PROVIDER ?? "").trim();

const edgeCompose = `
name: gcp-edge
services:
  api:
    image: ghcr.io/example/api:1.0
    ports: ["8080:3000"]
    depends_on: [worker-db, cache]
    environment:
      PORT: "3000"
      PEER: http://peer:4000
      DB_HOST: worker-db
      DB_PORT: "3306"
      DATABASE_URL: mysql://worker-db/shop
      EXTERNAL_DATABASE_URL: postgres://db.example.com/app
      API_TOKEN_FILE: /run/secrets/token
  peer:
    image: ghcr.io/example/peer:1.0
    expose: ["4000"]
    environment:
      PEER: ws://api:3000/socket
  worker:
    image: ghcr.io/example/worker:1.0
    command: ["run"]
    depends_on: [cache]
    environment:
      REDIS_URL: redis://cache:6379
  worker-db:
    image: mysql:8.0
  cache:
    image: redis:7
`;

describe.skipIf(selected !== "" && selected !== "gcp")("GCP production Terraform", () => {
  for (const name of ["minishop", "edge"]) {
    it(`${name}: validates and plans production infrastructure`, () => {
      const dir = mkdtempSync(join(tmpdir(), `dodeploy-gcp-production-${name}-`));
      const inputDir = mkdtempSync(join(tmpdir(), "dodeploy-gcp-input-"));
      let input = join(root, "tests/compose/fixtures/minishop.yaml");
      if (name === "edge") {
        input = join(inputDir, "compose.yaml");
        writeFileSync(input, edgeCompose);
      }
      const result = spawnSync(
        rustBin,
        [
          "generate",
          input,
          "--provider",
          "gcp",
          "--budget",
          "production",
          "--no-interview",
          "--out",
          dir,
          "--json",
        ],
        { cwd: root, encoding: "utf8", timeout: 60_000 },
      );
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(verifyTerraform(dir, { provider: "gcp", strict: true })).toMatchObject({
        validation: { passed: true },
        mockPlan: { passed: true },
      });
      expect(readFileSync(join(dir, "providers.tf"), "utf8")).toContain('backend "gcs"');
      expect(readFileSync(join(dir, "data.tf"), "utf8")).toContain('"REGIONAL"');
      expect(readFileSync(join(dir, "compute.tf"), "utf8")).toContain(
        "google_secret_manager_secret",
      );

      const varsPath = join(dir, "catalog.auto.tfvars.json");
      const vars = JSON.parse(readFileSync(varsPath, "utf8"));
      vars.db_password = "short";
      writeFileSync(varsPath, JSON.stringify(vars));
      const invalid = spawnSync("terraform", [`-chdir=${dir}`, "test", "-no-color"], {
        encoding: "utf8",
        timeout: 180_000,
        env: { ...process.env, TF_IN_AUTOMATION: "1", TF_INPUT: "0" },
      });
      expect(invalid.status).not.toBe(0);
      expect(`${invalid.stdout}\n${invalid.stderr}`).toContain(
        "Database password must contain 12 to 128 characters.",
      );
    }, 600_000);
  }
});
