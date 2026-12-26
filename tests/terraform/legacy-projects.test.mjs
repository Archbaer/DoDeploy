import { spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verifyTerraform } from "../helpers/terraform.mjs";
import { awsAppRunnerIR, awsEc2IR, awsMixedTargetIR, dbIR } from "./legacy-fixtures.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const rustBin = process.env.DODEPLOY_RUST_BIN ?? join(root, "rust/target/release/dodeploy");
const selected = process.env.DODEPLOY_TEST_PROVIDER;
const mysqlIR = {
  ...dbIR,
  compute: dbIR.compute.map((unit) => ({ ...unit, dependsOn: ["db"] })),
  datastores: [{ name: "db", engine: "mysql", version: "8.0.36-oraclelinux8", detected: true }],
  network: { ...dbIR.network, securityGroupRules: [{ from: "api", to: "db", port: 3306 }] },
};
const cases = [
  { name: "PostgreSQL and Redis", input: dbIR, providers: ["aws", "gcp", "azure"] },
  { name: "MySQL", input: mysqlIR, providers: ["aws", "gcp", "azure"] },
  { name: "AWS EC2 target", input: awsEc2IR, providers: ["aws"] },
  { name: "AWS App Runner target", input: awsAppRunnerIR, providers: ["aws"] },
  { name: "AWS mixed targets", input: awsMixedTargetIR, providers: ["aws"] },
];

describe("legacy Terraform integration cases", () => {
  for (const scenario of cases) {
    for (const providerId of scenario.providers.filter((id) => !selected || id === selected)) {
      it(`${scenario.name} (${providerId})`, () => {
        const dir = mkdtempSync(join(tmpdir(), `dodeploy-legacy-${providerId}-`));
        const specPath = join(dir, "spec.json");
        writeFileSync(specPath, JSON.stringify(scenario.input));
        const outDir = join(dir, "out");
        const result = spawnSync(
          rustBin,
          [
            "generate",
            "--spec",
            specPath,
            "--provider",
            providerId,
            "--no-interview",
            "--out",
            outDir,
            "--json",
          ],
          { cwd: root, encoding: "utf8", timeout: 60_000, maxBuffer: 20 * 1024 * 1024 },
        );
        if (result.error) throw new Error(`failed to run ${rustBin}: ${result.error.message}`);
        if (result.status !== 0) {
          throw new Error(
            `${scenario.name} (${providerId}) generation failed (${result.status}): ${result.stdout}\n${result.stderr}`,
          );
        }
        expect(
          verifyTerraform(outDir, { provider: providerId, strict: true }).validation.passed,
        ).toBe(true);
      }, 600_000);
    }
  }
});
