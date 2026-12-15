#!/usr/bin/env node
import { readFileSync, writeFileSync } from "node:fs";

const TARGETS = [
  { target: "aarch64-apple-darwin", placeholder: "SHA256_AARCH64_APPLE_DARWIN" },
  { target: "x86_64-apple-darwin", placeholder: "SHA256_X86_64_APPLE_DARWIN" },
  { target: "aarch64-unknown-linux-musl", placeholder: "SHA256_AARCH64_UNKNOWN_LINUX_MUSL" },
  { target: "x86_64-unknown-linux-musl", placeholder: "SHA256_X86_64_UNKNOWN_LINUX_MUSL" },
];

const TEMPLATE_URL = new URL("./homebrew/dodeploy.rb.tmpl", import.meta.url);

function usage() {
  console.error(
    "usage: node packaging/render-homebrew-formula.mjs --version VERSION --checksums PATH --output PATH",
  );
  process.exit(1);
}

function parseArgs(argv) {
  const options = {};
  for (let index = 0; index < argv.length; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (!value || !["--version", "--checksums", "--output"].includes(flag)) usage();
    if (flag in options) throw new Error(`duplicate option: ${flag}`);
    options[flag.slice(2)] = value;
  }
  if (!options.version || !options.checksums || !options.output) usage();
  return options;
}

function parseChecksums(text) {
  const checksums = new Map();
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const match = line.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
    if (!match) throw new Error(`malformed checksum line: ${rawLine}`);
    checksums.set(match[2].trim(), match[1].toLowerCase());
  }
  return checksums;
}

try {
  const options = parseArgs(process.argv.slice(2));
  const version = options.version.replace(/^v/, "");
  if (!/^[0-9A-Za-z.+-]+$/.test(version)) throw new Error(`invalid version: ${options.version}`);

  const checksums = parseChecksums(readFileSync(options.checksums, "utf8"));
  const values = new Map([
    ["VERSION", version],
    ...TARGETS.map(({ target, placeholder }) => {
      const asset = `dodeploy-v${version}-${target}.tar.gz`;
      const digest = checksums.get(asset);
      if (!digest) throw new Error(`missing checksum for ${asset}`);
      return [placeholder, digest];
    }),
  ]);

  let formula = readFileSync(TEMPLATE_URL, "utf8");
  for (const [key, value] of values) {
    formula = formula.replaceAll(`{{${key}}}`, value);
  }
  const unresolved = formula.match(/\{\{[^}]+\}\}/);
  if (unresolved) throw new Error(`unresolved template placeholder: ${unresolved[0]}`);

  writeFileSync(options.output, formula);
} catch (error) {
  console.error(`error: ${error.message}`);
  process.exit(1);
}
