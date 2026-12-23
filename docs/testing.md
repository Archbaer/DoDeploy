# Testing and golden parity

DoDeploy has four main verification layers: TypeScript unit/integration tests, Rust tests, golden output parity between TS and Rust, and strict Terraform verification. Tests do not use cloud credentials or deploy anything.

## Test layers

| Layer | Command | Scope |
| --- | --- | --- |
| TypeScript Vitest | `npm test` / `npm run test:coverage` | All `tests/**/*.test.ts` except `tests/terraform/**`: Compose parsing/validation/normalization/ports/edge cases, IR schema, provider rules, renderers, HCL escaping/alignment, deferred comments, interview parity/drivers, CLI text/JSON/PTY/interview, doctor, write behavior, scenarios catalog, Terraform config unit checks. Coverage thresholds 80% for statements/branches/functions/lines on `src/**` excluding `src/bin.ts`, `src/cli.ts`, and `src/**/index.ts`. |
| Strict Terraform suite | `npm run test:terraform` | `tests/terraform/**/*.test.ts` via `vitest.terraform.config.ts`; Terraform 1.9.8 required (CI also verifies Python 3 availability). |
| Rust tests | `cd rust && cargo test --locked` | 112 tests currently, embedded in modules (compose, IR validation, HCL, interview/greenfield/NDJSON, providers, capabilities, MCP, generate, result, doctor). CI also runs `cargo fmt --check` and `cargo clippy --all-targets --locked -- -D warnings` and builds release `--locked`. |
| Golden parity | `npm run test:golden` / `npm run test:golden:rust` | 78 cases shared between TS and Rust; exact stdout, stderr, exit status, and generated files. |
| Guard/quality | `npm run ci` | Exact npm versions, engines contract, Biome, `tsc --noEmit`, Vitest coverage, build. CI adds CLI smoke and `audit-ci --high`. |
| Benchmark (optional) | `npm run bench` / `node scripts/bench.mjs --runner rust` | Startup and small-fixture generation latency; Rust CI runs an informational 3-run smoke check, no threshold gate. |

## TypeScript tests

`vitest.config.ts` excludes `tests/terraform` from the default run. Important files include:

- `tests/compose/*` — parser, schema, normalization, port forms, edge fixtures.
- `tests/ir/*`, `tests/rules/*`, `tests/providers/*` — IR schema, rule ordering/filtering, database version mapping.
- `tests/render/*` — AWS/GCP/Azure render semantics, runtime options, HCL formatting/escaping, deferred comments/secret non-leakage, write failures, Terraform validate scenarios (non-strict).
- `tests/interview/*` — scripted interview flows, parity primitives, Clack driver.
- `tests/cli*.test.ts` — help/banner width behavior, commands, JSON envelope schema, PTY interaction, `interview.json_unsupported`, `interview.tty_required`.
- `tests/doctor.test.ts` — advisory Terraform, runtime, critical compose failures.
- `tests/scenarios/catalog.test.ts` and `tests/terraform/mock-plan.test.ts` — scenario catalog accounting: 37 successful scenarios and 7 negative/failure scenarios.

## Strict Terraform verification

`npm run test:terraform` runs:

```bash
DODEPLOY_REQUIRE_TERRAFORM=1 vitest run --config vitest.terraform.config.ts
```

`tests/terraform/scenarios.test.ts` requires `DODEPLOY_REQUIRE_TERRAFORM=1` and selects providers from `DODEPLOY_TEST_PROVIDER` or all three. For every valid scenario/provider pair it generates a fileset and calls `verifyTerraform(dir, {provider, strict: true})`, which requires exactly Terraform 1.9.8 and runs:

1. `terraform fmt -check -diff -recursive`
2. `terraform init -backend=false -input=false -no-color` (downloads/caches providers, no remote backend)
3. `terraform validate -json` (must report valid, zero errors)
4. `terraform test -no-color` with a generated `catalog.tftest.hcl` using `mock_provider "<aws|google|azurerm>"` and a `run` block with `command = plan`, plus synthetic `TF_VAR_*` values (`db_password`, image URIs, region/project/CIDR). AWS mock data sources supply realistic availability zones, partition, and AMI.

Invalid scenarios assert expected diagnostics and that no partial output (or a preserved unwritable target file) remains. The helper sets `TF_IN_AUTOMATION=1`, `TF_INPUT=0`, no color, long timeouts (600s per test), and disables file parallelism because the shared provider cache is not concurrent-writer safe. Logs (`terraform-format.log`, `terraform-init.log`, `terraform-validation.json`, `terraform-test.log`) stay in each temporary output directory; CI uploads `terraform-junit.xml` and `/tmp/dodeploy-*` evidence artifacts.

Terraform provider downloads need network access the first time unless cached (`TF_PLUGIN_CACHE_DIR` in CI). No cloud credentials are used and nothing is applied.

## Golden parity

`scripts/golden-parity.mjs` compares the CLI against frozen snapshots in `tests/golden/` (see [tests/golden/README.md](../tests/golden/README.md)).

- 78 cases in `tests/golden/cases.json`:
  - 60 standard generation cases covering fixtures `C01`–`C20` across provider combinations (five earlier standard cases preserved), invoked with `--budget balanced --name demo --no-interview --out {out} --json`.
  - 9 analyze cases, including missing input, invalid shape, bad YAML, unknown provider, and edge fixtures.
  - 9 generate error/usage cases: missing file, invalid shape, unknown provider, unknown budget, malformed usage, unsupported JSON interview, invalid port (`E05`), invalid sizing (`E13`), label collision (`E15`).
- Each case directory holds exact `stdout.txt`, `stderr.txt`, `exit.txt`, and optional `files/` tree.
- TS runner executes `node --import tsx src/bin.ts`; Rust runner executes `rust/target/release/dodeploy` by default (`--rust-bin PATH` overrides). Cases with `{out}` run in a fresh temp directory, and any temp path appearing in stdout/stderr fails the comparison.
- Only one normalization exists: `analyze-bad-yaml` normalizes the parser-specific prose after `invalid YAML: ` while still comparing code, stage, severity, status, and exit code. Everything else is byte-for-byte.
- Intentional exclusions: environment/runtime-dependent `doctor` checks, help/banner/version output, and interactive TTY behavior.

Commands:

```bash
npm run test:golden                         # TS runner, 78 cases
npm run test:golden:rust                    # Rust runner (build release first)
node scripts/golden-parity.mjs --runner ts --filter analyze-
node scripts/golden-parity.mjs --runner rust --rust-bin rust/target/release/dodeploy
```

Expected success output is `golden parity OK: 78 cases (<runner>)`. On mismatch it prints `FAIL <id>` plus the first differing line/buffer size or missing/unexpected files and exits non-zero.

Update policy: goldens are frozen TypeScript behavior. Only explicit maintainers update them after reviewing the diff:

```bash
node scripts/golden-parity.mjs --runner ts --update
```

`--update` is refused for `--runner rust`. CI never auto-blesses goldens; the Rust CI job runs `node scripts/golden-parity.mjs --runner rust` after building release.

## Rust tests

`cargo test --locked` currently lists 112 tests. They cover:

- Compose normalization fixtures and edge cases (ports, profiles/anchors, volumes, env shapes, invalid IR, healthcheck, version defaults).
- Provider recommendations/render behavior for AWS/GCP/Azure, deferred TODO escaping, database version mapping.
- Greenfield and Compose-adaptive scripting, source `mixed` handling, invalid port re-prompting, target/budget ordering.
- NDJSON transcript validation and EOF structured errors; MCP initialize/notifications/tools/resources/error handling/preview-write behavior; result envelope ordering; HCL alignment/escaping; spec defaults/preview non-write.

Rust CI also checks formatting and warnings, builds the release binary, and runs golden parity. No cloud or Terraform calls occur in Rust unit tests.

## Benchmark script

`scripts/bench.mjs` measures two workloads: `dodeploy --version` startup and `generate tests/compose/fixtures/frontend-api-db.yaml --provider aws --budget balanced --name bench --no-interview --out <temp>`. It runs one warmup plus N runs (default 10), reports min/median/p95 in ms, supports `--runner ts|rust`, `--rust-bin`, `--runs`, `--json`. TS requires `npm run build` (`dist/bin.js`); Rust requires `cargo build --release --locked`. CI runs a 3-run Rust smoke check (`--json`, informational only); no benchmark numbers or thresholds are baked in; measure on your machine.

## Gaps and rules of thumb

- Golden parity intentionally omits `doctor`, human help/banner/version, and TTY prompts; TS has PTY/CLI tests for interactive behavior. Changing presentation text does not require golden updates, but changing JSON or generated HCL does.
- Generated HCL validation proves formatting/init/validate/mock plan; it does not prove cloud provisioning or runtime behavior.
- Do not weaken strict Terraform checks, coverage thresholds, exact-version guards, or parser-normalization exceptions to make a change pass; fix the underlying output instead.
- Rust is the primary implementation with TS as parity oracle; Rust is the 1.0.0 release distribution. See [ci.md](ci.md) for exact CI workflow wiring.
