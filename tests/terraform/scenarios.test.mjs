import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verifyTerraform } from "../helpers/terraform.mjs";
import { scenariosFor } from "../scenarios/catalog.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const rustBin = process.env.DODEPLOY_RUST_BIN ?? join(root, "rust/target/release/dodeploy");
const selected = (process.env.DODEPLOY_TEST_PROVIDER ?? "").trim();
const providers = selected ? [selected] : ["aws", "gcp", "azure"];
const validCases = scenariosFor(selected || "aws").filter(
  (scenario) => scenario.expectedOutcome !== "error",
);
const invalidCases = scenariosFor(selected || "aws").filter(
  (scenario) => scenario.expectedOutcome === "error",
);

function generate(args) {
  const result = spawnSync(rustBin, ["generate", ...args], {
    cwd: root,
    encoding: "utf8",
    timeout: 60_000,
    maxBuffer: 20 * 1024 * 1024,
  });
  if (result.error) throw new Error(`failed to run ${rustBin}: ${result.error.message}`);
  return result;
}

function parseResult(result, context) {
  const text = (result.stdout ?? "").trim();
  if (!text) throw new Error(`${context}: no JSON output; stderr=${result.stderr ?? ""}`);
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${context}: invalid JSON output: ${text}`);
  }
}

describe("required Terraform scenario integration", () => {
  it("runs every required provider case without skips", () => {
    if (process.env.DODEPLOY_REQUIRE_TERRAFORM !== "1") {
      throw new Error(
        "Strict suite requires DODEPLOY_REQUIRE_TERRAFORM=1; run npm run test:terraform",
      );
    }
    expect(providers.length).toBeGreaterThan(0);
    expect(validCases).toHaveLength(37);
    expect(invalidCases).toHaveLength(7);
  });
  for (const provider of providers) {
    for (const scenario of scenariosFor(provider).filter(
      (item) => item.expectedOutcome !== "error",
    )) {
      it(`${scenario.id} ${provider}: fmt, init, validate, mocked plan`, () => {
        const outDir = mkdtempSync(join(tmpdir(), `dodeploy-${scenario.id}-${provider}-`));
        const composePath = join(root, "tests/compose/fixtures", scenario.fixture ?? "");
        const result = generate([
          composePath,
          "--provider",
          provider,
          "--no-interview",
          "--out",
          outDir,
          "--json",
        ]);
        if (result.status !== 0) {
          throw new Error(
            `${scenario.id} generation failed (${result.status}): ${result.stdout}\n${result.stderr}`,
          );
        }
        const payload = parseResult(result, scenario.id);
        if (payload.status === "error") {
          throw new Error(
            `${scenario.id} generation failed: ${JSON.stringify(payload.diagnostics)}`,
          );
        }
        const check = verifyTerraform(outDir, { provider, strict: true });
        expect(check).toMatchObject({
          formatting: { passed: true },
          initialization: { passed: true },
          validation: { passed: true },
          mockPlan: { passed: true },
        });
      }, 600_000);
    }
  }
  for (const provider of providers) {
    for (const scenario of scenariosFor(provider).filter(
      (item) => item.expectedOutcome === "error",
    )) {
      it(`${scenario.id} ${provider}: fails with expected diagnostic and no partial output`, () => {
        const temp = mkdtempSync(join(tmpdir(), `dodeploy-${scenario.id}-${provider}-`));
        const outDir =
          scenario.failure === "unwritable-output"
            ? join(temp, "not-a-directory")
            : join(temp, "out");
        if (scenario.failure === "unwritable-output") writeFileSync(outDir, "preserve-me");
        if (!scenario.fixture && scenario.failure !== "unreadable-input") {
          throw new Error(`${scenario.id} missing Compose fixture`);
        }
        const composePath =
          scenario.failure === "unreadable-input"
            ? join(temp, "missing-compose.yaml")
            : join(root, "tests/compose/fixtures", scenario.fixture ?? "");
        const result = generate([
          composePath,
          "--provider",
          provider,
          "--no-interview",
          "--out",
          outDir,
          "--json",
        ]);
        expect(result.status).toBe(1);
        const payload = parseResult(result, scenario.id);
        expect(payload.status).toBe("error");
        for (const expected of scenario.expectedDiagnostics) {
          expect(
            payload.diagnostics.some((diagnostic) => diagnostic.message.includes(expected)),
          ).toBe(true);
        }
        expect(readdirSync(temp).sort()).toEqual(
          scenario.failure === "unwritable-output" ? ["not-a-directory"] : [],
        );
        if (scenario.failure === "unwritable-output")
          expect(readFileSync(outDir, "utf8")).toBe("preserve-me");
      }, 30_000);
    }
  }
});
