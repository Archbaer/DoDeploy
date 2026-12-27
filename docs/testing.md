# Testing and golden parity

DoDeploy has three verification layers: Rust tests, golden output parity, and strict Terraform verification. Tests use no cloud credentials and deploy nothing.

## Test layers

| Layer | Command | Scope |
| --- | --- | --- |
| Rust tests | `cd rust && cargo test --locked` | 272 unit and integration tests covering Compose, IR validation, HCL, interview/greenfield/NDJSON, providers, capabilities, MCP, lifecycle/regeneration, security, generate, result, and doctor. CI also runs `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo build --release --locked`. |
| Rust coverage | `cd rust && cargo llvm-cov --locked --all-targets --fail-under-lines 80 --summary-only` | CI job `rust-coverage` gates total line coverage at 80%; local baseline is ~83.5%. Requires `cargo-llvm-cov` and `llvm-tools-preview`. |
| Golden parity | `npm run test:golden` (requires release binary) | 78 cases against frozen snapshots; exact stdout, stderr, exit status, and generated files. |
| Strict Terraform suite | `npm run test:terraform` | `tests/terraform/**/*.test.mjs` via `vitest.terraform.config.mjs`; generates with the Rust binary; Terraform 1.9.8 and Python 3 required. |
| Guard/quality | `npm run ci` | Exact npm versions, engines contract, Biome. CI adds `npx audit-ci --high`. |
| Benchmark smoke | `npm run bench` | Startup and small-fixture generation latency; Rust CI runs an informational 3-run check, no threshold gate. |

## Strict Terraform verification

`npm run test:terraform` runs:

```bash
DODEPLOY_REQUIRE_TERRAFORM=1 vitest run --config vitest.terraform.config.mjs
```

`tests/terraform/scenarios.test.mjs` and `legacy-projects.test.mjs` spawn `rust/target/release/dodeploy` (`DODEPLOY_RUST_BIN` overrides). `DODEPLOY_REQUIRE_TERRAFORM=1` is required; `DODEPLOY_TEST_PROVIDER` selects one provider or all three. For every valid scenario/provider pair the test generates a fileset and calls `verifyTerraform(dir, { provider, strict: true })`, which requires exactly Terraform 1.9.8 and runs:

1. `terraform fmt -check -diff -recursive`
2. `terraform init -backend=false -input=false -no-color` (downloads/caches providers, no remote backend)
3. `terraform validate -json` (must report valid, zero errors)
4. `terraform test -no-color` with a generated `catalog.tftest.hcl` using `mock_provider "<aws|google|azurerm>"` and a `run` block with `command = plan`, plus synthetic `TF_VAR_*` values (`db_password`, image URIs, region/project/CIDR). AWS mock data sources supply realistic availability zones, partition, and AMI.

`tests/terraform/production-shared.test.mjs` checks production minishop, HTTPS, multiple databases, secret redaction, naming collisions, and protected regeneration. `verifyTerraform` accepts optional `variables` overrides and Terraform test `assertions` for checking planned values. A real deployment to a disposable cloud account is still needed to verify cloud-specific behavior before a release.

`tests/terraform/ecommerce.test.mjs` uses `tests/compose/fixtures/ecommerce.yaml` on every provider to check service and datastore connections, image digests, secret redaction, diagnostics, stable passwords, and rejected provider switches. It also verifies database TLS options, Compose aliases and interpolation, and delivery of Compose secrets and environment files.

Invalid scenarios assert expected diagnostics and that no partial output (or a preserved unwritable target file) remains. The helper sets `TF_IN_AUTOMATION=1`, `TF_INPUT=0`, no color, long timeouts (600s per test), and disables file parallelism because the shared provider cache is not concurrent-writer safe. Logs (`terraform-format.log`, `terraform-init.log`, `terraform-validation.json`, `terraform-test.log`) stay in each temporary output directory; CI uploads `terraform-junit.xml` and `/tmp/dodeploy-*` evidence artifacts.

Terraform provider downloads need network access the first time unless cached (`TF_PLUGIN_CACHE_DIR` in CI). No cloud credentials are used and nothing is applied.

## Golden parity

`scripts/golden-parity.mjs` compares the Rust CLI against frozen snapshots in `tests/golden/` (see [tests/golden/README.md](../tests/golden/README.md)).

- 78 cases in `tests/golden/cases.json`:
  - 60 standard generation cases covering fixtures `C01`–`C20` across provider combinations (five earlier standard cases preserved), invoked with `--budget balanced --name demo --no-interview --out {out} --json`.
  - 9 analyze cases, including missing input, invalid shape, bad YAML, unknown provider, and edge fixtures.
  - 9 generate error/usage cases: missing file, invalid shape, unknown provider, unknown budget, malformed usage, unsupported JSON interview, invalid port (`E05`), invalid sizing (`E13`), label collision (`E15`).
- Each case directory holds exact `stdout.txt`, `stderr.txt`, `exit.txt`, and optional `files/` tree.
- The runner executes `rust/target/release/dodeploy` by default (`--rust-bin PATH` overrides). Cases with `{out}` run in a fresh temp directory, and any temp path appearing in stdout/stderr fails the comparison.
- Only one normalization exists: `analyze-bad-yaml` normalizes the parser-specific prose after `invalid YAML: ` while still comparing code, stage, severity, status, and exit code. Everything else is byte-for-byte.
- Intentional exclusions: environment/runtime-dependent `doctor` checks, help/banner/version output, and interactive TTY behavior.

Commands:

```bash
(cd rust && cargo build --release --locked)
npm run test:golden
node scripts/golden-parity.mjs --rust-bin rust/target/release/dodeploy --filter analyze-
```

Expected success output is `golden parity OK: 78 cases (rust)`. On mismatch it prints `FAIL <id>` plus the first differing line/buffer size or missing/unexpected files and exits non-zero. Snapshots are frozen reviewed behavior; CI never auto-blesses them.

## Rust tests

`cargo test --locked` currently lists 272 tests. They cover:

- Compose normalization fixtures and edge cases (ports, profiles/anchors, volumes, env shapes, invalid IR, healthcheck, version defaults).
- Provider recommendations/render behavior for AWS/GCP/Azure, deferred TODO escaping, database version mapping.
- Greenfield and Compose-adaptive scripting, source `mixed` handling, invalid port re-prompting, target/budget ordering.
- NDJSON transcript validation and EOF structured errors; MCP initialize/notifications/tools/resources/error handling/preview-write behavior; result envelope ordering; HCL alignment/escaping; spec defaults/preview non-write; `--fail-on-deferred` exit behavior.

Rust CI also checks formatting and warnings, builds the release binary, runs golden parity and benchmark smoke, and enforces the 80% line-coverage gate via `cargo llvm-cov`. No cloud or Terraform calls occur in Rust unit tests.

## Benchmark script

`scripts/bench.mjs` measures two workloads: `dodeploy --version` startup and `generate tests/compose/fixtures/frontend-api-db.yaml --provider aws --budget balanced --name bench --no-interview --out <temp>`. It runs one warmup plus N runs (default 10), reports min/median/p95 in ms, supports `--rust-bin`, `--runs`, `--json`. It requires `cargo build --release --locked`. CI runs a 3-run smoke check (`--json`, informational only); no benchmark numbers or thresholds are baked in; measure on your machine.

## Gaps and rules of thumb

- Golden parity intentionally omits `doctor`, human help/banner/version, and TTY prompts. Changing presentation text does not require golden updates, but changing JSON or generated HCL does.
- Generated HCL validation proves formatting/init/validate/mock plan; it does not prove cloud provisioning or runtime behavior.
- Do not weaken strict Terraform checks, exact-version guards, or parser-normalization exceptions to make a change pass; fix the underlying output instead.
- Rust is the implementation and 0.6.0 release distribution. See [ci.md](ci.md) for exact CI workflow wiring.
