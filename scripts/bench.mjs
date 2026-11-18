#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const fixture = join(root, "tests/compose/fixtures/frontend-api-db.yaml");
const distBin = join(root, "dist/bin.js");

function parseArgs(argv) {
  const opts = {
    runner: "ts",
    rustBin: "rust/target/release/dodeploy",
    runs: 10,
    json: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const next = () => {
      if (i + 1 >= argv.length) die(`Missing value for ${arg}`);
      return argv[++i];
    };
    if (arg === "--runner") opts.runner = next();
    else if (arg === "--rust-bin") opts.rustBin = next();
    else if (arg === "--runs") opts.runs = next();
    else if (arg === "--json") opts.json = true;
    else die(`Unknown argument: ${arg}`);
  }
  if (opts.runner !== "ts" && opts.runner !== "rust") {
    die(`Invalid --runner "${opts.runner}" (expected ts or rust)`);
  }
  const runs = Number(opts.runs);
  if (!Number.isInteger(runs) || runs < 1) {
    die(`Invalid --runs "${opts.runs}" (expected positive integer)`);
  }
  opts.runs = runs;
  return opts;
}

function die(message) {
  console.error(`bench: ${message}`);
  process.exit(1);
}

function buildCommand(opts) {
  if (opts.runner === "ts") {
    if (!existsSync(distBin)) {
      die(`Missing TS build: ${distBin}. Run "npm run build" first.`);
    }
    return (args) => [process.execPath, [distBin, ...args]];
  }
  const rustBin = resolve(root, opts.rustBin);
  if (!existsSync(rustBin)) {
    die(`Missing Rust binary: ${rustBin}. Build it with "cargo build --release" first.`);
  }
  return (args) => [rustBin, args];
}

function measure(cmdFor, makeArgs) {
  const times = [];
  for (let i = -1; i < opts.runs; i++) {
    const dir = makeArgs.temp && mkdtempSync(join(tmpdir(), "dodeploy-bench-"));
    try {
      const [cmd, args] = cmdFor(makeArgs.args(dir));
      const start = performance.now();
      const result = spawnSync(cmd, args, {
        cwd: root,
        stdio: "ignore",
        timeout: 15_000,
      });
      const elapsed = performance.now() - start;
      if (result.error) die(`Command failed: ${result.error.message}`);
      if (result.signal) die(`Command terminated by signal ${result.signal}`);
      if (result.status !== 0) die(`Command exited with status ${result.status}`);
      if (i >= 0) times.push(elapsed);
    } finally {
      if (dir) rmSync(dir, { recursive: true, force: true });
    }
  }
  return summarize(times);
}

function summarize(times) {
  const sorted = [...times].sort((a, b) => a - b);
  const n = sorted.length;
  const mid = Math.floor(n / 2);
  const median = n % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
  return {
    min: sorted[0],
    median,
    p95: sorted[Math.max(0, Math.ceil(0.95 * n) - 1)],
  };
}

const opts = parseArgs(process.argv.slice(2));
const cmdFor = buildCommand(opts);

const workloads = [
  {
    name: "startup (--version)",
    temp: false,
    args: () => ["--version"],
  },
  {
    name: "generate (small fixture)",
    temp: true,
    args: (out) => [
      "generate",
      fixture,
      "--provider",
      "aws",
      "--budget",
      "balanced",
      "--name",
      "bench",
      "--no-interview",
      "--out",
      out,
    ],
  },
];

const results = workloads.map((w) => ({
  workload: w.name,
  runs: opts.runs,
  ...measure(cmdFor, { temp: w.temp, args: w.args }),
}));

if (opts.json) {
  console.log(JSON.stringify({ runner: opts.runner, runs: opts.runs, results }, null, 2));
} else {
  console.log(`Runner: ${opts.runner}`);
  console.log(["Workload", "Runs", "Min (ms)", "Median (ms)", "p95 (ms)"].join("\t"));
  for (const r of results) {
    console.log(
      [r.workload, r.runs, r.min.toFixed(2), r.median.toFixed(2), r.p95.toFixed(2)].join("\t"),
    );
  }
}
