#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

function releaseTarget() {
  if (process.platform === "darwin" && process.arch === "arm64") return "aarch64-apple-darwin";
  if (process.platform === "darwin" && process.arch === "x64") return "x86_64-apple-darwin";
  if (process.platform === "linux" && process.arch === "x64") return "x86_64-unknown-linux-musl";
  if (process.platform === "linux" && process.arch === "arm64") return "aarch64-unknown-linux-musl";
  return null;
}

const target = releaseTarget();
if (target === null) {
  console.error(
    `dodeploy: unsupported platform ${process.platform}/${process.arch}; install via install.sh or Homebrew`,
  );
  process.exit(1);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const binary = join(root, "vendor", target, "dodeploy");
if (!existsSync(binary)) {
  console.error(
    `dodeploy: bundled binary missing for ${target}; reinstall @archbaer/dodeploy or use install.sh / Homebrew`,
  );
  process.exit(1);
}

const result = spawnSync(binary, process.argv.slice(2), { stdio: "inherit" });
if (result.error) {
  console.error(`dodeploy: failed to run bundled binary: ${result.error.message}`);
  process.exit(1);
}
process.exit(result.status ?? 1);
