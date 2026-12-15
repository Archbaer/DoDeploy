import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

try {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const goldenRoot = join(root, "tests/golden");
  const casesFile = join(goldenRoot, "cases.json");

  let runner = "ts";
  let rustBin = "rust/target/release/dodeploy";
  let update = false;
  let filter;

  const nextArg = (i, flag) => {
    const value = process.argv[i + 1];
    if (value === undefined) throw new Error(`${flag} requires a value`);
    return value;
  };

  for (let i = 2; i < process.argv.length; i++) {
    const arg = process.argv[i];
    if (arg === "--runner") runner = nextArg(i++, arg);
    else if (arg === "--rust-bin") rustBin = nextArg(i++, arg);
    else if (arg === "--update") update = true;
    else if (arg === "--filter") filter = nextArg(i++, arg);
    else throw new Error(`unknown argument: ${arg}`);
  }

  if (runner !== "ts" && runner !== "rust") {
    throw new Error(`unknown runner "${runner}" (expected ts|rust)`);
  }
  if (update && runner !== "ts") {
    throw new Error("--update is only allowed with --runner ts; goldens are frozen TS behavior");
  }

  const allCases = JSON.parse(readFileSync(casesFile, "utf8"));
  const cases =
    filter === undefined ? allCases : allCases.filter((entry) => entry.id.includes(filter));
  if (cases.length === 0) {
    throw new Error(`no golden cases match filter "${filter}"`);
  }

  function snapshotTree(dir) {
    const files = new Map();
    if (!existsSync(dir)) return files;
    const walk = (current, prefix) => {
      for (const entry of readdirSync(current, { withFileTypes: true })) {
        const relative = prefix === "" ? entry.name : `${prefix}/${entry.name}`;
        const absolute = join(current, entry.name);
        if (entry.isDirectory()) walk(absolute, relative);
        else if (entry.isFile()) files.set(relative, readFileSync(absolute));
        else throw new Error(`unsupported entry in output tree: ${relative}`);
      }
    };
    walk(dir, "");
    return new Map([...files.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
  }

  function execute(entry) {
    const hasOut = entry.args.includes("{out}");
    const outDir = hasOut ? mkdtempSync(join(tmpdir(), "dodeploy-golden-")) : undefined;
    try {
      const args = entry.args.map((arg) => (arg === "{out}" ? outDir : arg));
      const command =
        runner === "ts"
          ? { file: process.execPath, args: ["--import", "tsx", "src/bin.ts", ...args] }
          : { file: resolve(root, rustBin), args };
      const result = spawnSync(command.file, command.args, {
        cwd: root,
        encoding: "utf8",
        timeout: 30_000,
        maxBuffer: 20 * 1024 * 1024,
        stdio: ["ignore", "pipe", "pipe"],
      });
      if (result.error) {
        throw new Error(`${entry.id}: failed to run ${runner} runner: ${result.error.message}`);
      }
      if (result.status === null) {
        const reason = result.signal ? `signal ${result.signal}` : "unknown reason";
        throw new Error(`${entry.id}: process exited without status (${reason})`);
      }
      const stdout = result.stdout ?? "";
      const stderr = result.stderr ?? "";
      if (outDir !== undefined && (stdout.includes(outDir) || stderr.includes(outDir))) {
        throw new Error(`${entry.id}: output contains the temporary output path`);
      }
      return {
        stdout,
        stderr,
        status: result.status,
        files: outDir === undefined ? new Map() : snapshotTree(outDir),
      };
    } finally {
      if (outDir !== undefined) rmSync(outDir, { recursive: true, force: true });
    }
  }

  function writeGolden(id, actual) {
    const dir = join(goldenRoot, id);
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "stdout.txt"), actual.stdout, "utf8");
    writeFileSync(join(dir, "stderr.txt"), actual.stderr, "utf8");
    writeFileSync(join(dir, "exit.txt"), `${actual.status}\n`, "utf8");
    if (actual.files.size > 0) {
      const filesDir = join(dir, "files");
      for (const [relative, content] of actual.files) {
        const target = join(filesDir, ...relative.split("/"));
        mkdirSync(dirname(target), { recursive: true });
        writeFileSync(target, content);
      }
    }
  }

  const clip = (line) => {
    if (line === undefined) return "<eof>";
    return line.length > 120 ? `${line.slice(0, 120)}…` : line;
  };

  function textMismatch(label, expected, actual) {
    if (expected.equals(actual)) return null;
    const expectedLines = expected.toString("utf8").split("\n");
    const actualLines = actual.toString("utf8").split("\n");
    let index = 0;
    while (
      index < expectedLines.length &&
      index < actualLines.length &&
      expectedLines[index] === actualLines[index]
    ) {
      index++;
    }
    return (
      `${label} differs at line ${index + 1} ` +
      `(expected ${expected.length}B, actual ${actual.length}B): ` +
      `expected ${JSON.stringify(clip(expectedLines[index]))}, ` +
      `got ${JSON.stringify(clip(actualLines[index]))}`
    );
  }

  function normalizeStdout(entry, text) {
    if (entry.normalize !== "yaml-parse-error") return text;
    const parsed = JSON.parse(text);
    for (const diagnostic of parsed.diagnostics ?? []) {
      if (
        diagnostic.code === "input.invalid" &&
        diagnostic.stage === "parse" &&
        typeof diagnostic.message === "string" &&
        diagnostic.message.startsWith("invalid YAML: ")
      ) {
        diagnostic.message = "invalid YAML: <parser-specific>";
      }
    }
    return JSON.stringify(parsed);
  }

  function checkCase(entry, actual) {
    const dir = join(goldenRoot, entry.id);
    if (!existsSync(dir)) return [`missing golden directory tests/golden/${entry.id}`];
    const mismatches = [];
    const compare = (label, expected, actualValue) => {
      const detail = textMismatch(label, expected, actualValue);
      if (detail !== null) mismatches.push(detail);
    };
    compare(
      "stdout.txt",
      Buffer.from(normalizeStdout(entry, readFileSync(join(dir, "stdout.txt"), "utf8")), "utf8"),
      Buffer.from(normalizeStdout(entry, actual.stdout), "utf8"),
    );
    compare(
      "stderr.txt",
      readFileSync(join(dir, "stderr.txt")),
      Buffer.from(actual.stderr, "utf8"),
    );
    compare(
      "exit.txt",
      readFileSync(join(dir, "exit.txt")),
      Buffer.from(`${actual.status}\n`, "utf8"),
    );

    const expectedFiles = snapshotTree(join(dir, "files"));
    const paths = [...new Set([...expectedFiles.keys(), ...actual.files.keys()])].sort();
    for (const path of paths) {
      const expected = expectedFiles.get(path);
      const actualFile = actual.files.get(path);
      if (expected === undefined) mismatches.push(`files/${path}: unexpected file`);
      else if (actualFile === undefined) mismatches.push(`files/${path}: missing file`);
      else {
        const detail = textMismatch(`files/${path}`, expected, actualFile);
        if (detail !== null) mismatches.push(detail);
      }
    }
    return mismatches;
  }

  let failed = false;
  for (const entry of cases) {
    const actual = execute(entry);
    if (update) {
      writeGolden(entry.id, actual);
      console.log(`updated ${entry.id}`);
      continue;
    }
    const mismatches = checkCase(entry, actual);
    if (mismatches.length === 0) continue;
    failed = true;
    console.error(`FAIL ${entry.id}`);
    for (const detail of mismatches) console.error(`  ${detail}`);
  }

  if (failed) {
    process.exitCode = 1;
  } else if (update) {
    console.log(`golden baseline updated: ${cases.length} cases (${runner})`);
  } else {
    console.log(`golden parity OK: ${cases.length} cases (${runner})`);
  }
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}
