# Local development

Both CLIs live in this repository: the shipped TypeScript implementation in `src/` and the Rust parity implementation in `rust/`. Keep the TS implementation as the oracle while the rewrite is in its parity phase; release cutover is pending.

## Prerequisites

| Tool | Version / purpose |
| --- | --- |
| Node.js | `>=22.12` (`package.json` engines; CI covers 22.12.0 and 24). Required for TS CLI, tests, scripts, and Node-based golden/bench runners. |
| npm | Uses `package-lock.json` with `npm ci`. |
| Rust | Stable toolchain; `rustfmt` and `clippy` for CI-equivalent checks. `rust/Cargo.lock` is locked. |
| Terraform | Exactly `1.9.8` for `npm run test:terraform`; not needed for generation/unit tests. Network access or provider cache needed for `terraform init`. |
| Python 3 | Present in strict Terraform CI verification environment. |
| cargo-deny | Optional locally; CI installs it to run `cargo deny check advisories bans sources licenses`. |

No cloud credentials are needed for local generation, TS/Rust tests, golden parity, or mocked Terraform plans. Terraform `init/plan` of generated output from your own steps needs the relevant provider and credentials.

## Setup and common commands

```bash
npm ci
npm run dev -- --help
npm run ci
```

`npm run ci` runs `check:versions`, `check:engines`, `lint`, `typecheck`, `test:coverage`, and `build` (it does not include Terraform tests or golden parity).

| npm script | What it does |
| --- | --- |
| `dev` | `tsx src/bin.ts` (pass CLI args after `--`, e.g. `npm run dev -- analyze file.yaml --provider aws`). |
| `build` | `tsup` → `dist/bin.js`; `node dist/bin.js ...` runs the built CLI. |
| `start` | `node dist/bin.js`. |
| `test` | `vitest run`, excludes `tests/terraform/**`. |
| `test:watch` | `vitest` watch mode. |
| `test:coverage` | `vitest run --coverage` with 80% thresholds on non-entry `src/**`. |
| `test:terraform` | `DODEPLOY_REQUIRE_TERRAFORM=1 vitest run --config vitest.terraform.config.ts`. |
| `test:golden` | `node scripts/golden-parity.mjs --runner ts` (78 cases, TS source via tsx). |
| `test:golden:rust` | `node scripts/golden-parity.mjs --runner rust` (needs release binary). |
| `bench` | `node scripts/bench.mjs`; requires built TS `dist/bin.js`. |
| `lint` / `format` | `biome check .` / `biome format --write .`. |
| `typecheck` | `tsc --noEmit`. |
| `check:versions` | Fails if any dependency spec is not exact `x.y.z`. |
| `check:engines` | Verifies declared minimum Node satisfies production dependency engines. |
| `ci` | Local aggregate matching the quality gate minus Terraform/golden/audit/smoke. |

A `lefthook.yml` pre-commit hook runs `npx biome ci .` and `npx tsc --noEmit` when lefthook hooks are installed.

## Rust development

```bash
cd rust
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked            # currently 56 tests
cargo build --release --locked
cargo deny check advisories bans sources licenses   # if cargo-deny is installed
```

The debug/release binaries are `rust/target/debug/dodeploy` and `rust/target/release/dodeploy`. `rust/target/` is ignored. From the repo root:

```bash
(cd rust && cargo build --release --locked)
rust/target/release/dodeploy --version
rust/target/release/dodeploy capabilities --json
rust/target/release/dodeploy analyze tests/compose/fixtures/web-db-redis.yaml --provider aws --json
```

The release binary is required for golden parity (`--rust-bin` can point elsewhere). `cargo lock` changes are locked in CI via `--locked`.

## Golden parity and Terraform verification

```bash
npm run test:golden          # TS runner; executes src/bin.ts via tsx, no build required
npm run test:golden:rust     # requires cargo build --release --locked first
npm run test:terraform       # Terraform 1.9.8; provider matrix or DODEPLOY_TEST_PROVIDER=aws
```

- Goldens live in `tests/golden/` and are frozen TypeScript output. Never update casually; only maintainers run `node scripts/golden-parity.mjs --runner ts --update` after reviewing the diff. Rust updates are refused. Use `--filter <substring>` for focused runs.
- For local Terraform verification, install Terraform 1.9.8 exactly (`terraform version -json` must report `1.9.8`), ensure Python 3 is available, and allow provider downloads/cache. Optional `DODEPLOY_TEST_PROVIDER=aws|gcp|azure` narrows scenarios; `DODEPLOY_REQUIRE_TERRAFORM=1` is set by the script and required by the suite.
- The strict helper runs `fmt -check -diff -recursive`, `init -backend=false`, `validate -json`, and mocked `terraform test` plans with synthetic `TF_VAR_*` values. It does not deploy or use cloud credentials.
- More detail: [testing.md](testing.md).

## Benchmarks

```bash
npm run build
node scripts/bench.mjs --runner ts --runs 10 --json

(cd rust && cargo build --release --locked)
node scripts/bench.mjs --runner rust --runs 10 --json
```

The script measures `--version` startup and small-fixture `generate` (temp output dir), reporting min/median/p95 in milliseconds with one warm-up run. It has no pass/fail threshold and CI does not gate on it.

## Repository layout

| Path | Role |
| --- | --- |
| `src/` | TypeScript CLI/renderers/interview (shipped oracle). |
| `rust/src/` | Rust rewrite, including capabilities/NDJSON/MCP; `rust/Cargo.toml`, `rust/Cargo.lock`, `rust/deny.toml`. |
| `tests/` | Vitest suites, Compose fixtures, golden corpus, Terraform helpers/scenarios. |
| `scripts/` | `golden-parity.mjs`, `bench.mjs`, exact-version and engines guards, AI CLI eval/bench helpers. |
| `packaging/`, `install.sh` | Rust release installer, Homebrew template, formula renderer (release/cutover pending). |
| `.github/workflows/` | `ci.yml`, `release.yml` (TS npm), `release-rust.yml` (Rust assets). |
| `docs/` | Documentation (this directory). |

## Style and change discipline

- TypeScript formatting/lint via Biome; Rust via `cargo fmt` and `cargo clippy -D warnings`.
- npm dependency versions are exact; changing one requires updating `package-lock.json` and passing `check:versions`/`check:engines`.
- If output JSON or generated HCL changes intentionally, update goldens only via the TS runner after reviewing exact diffs, and keep Rust parity passing.
- Keep changes local-only: no cloud SDK/HTTP calls, no auto-provisioning, and no secrets in generated env blocks or fixtures beyond synthetic test sentinels.
- Do not edit `docs/rust-rewrite-plan.md` during feature work; treat release cutover, macOS signing/notarization, and Homebrew tap publication as pending unless repository release state proves otherwise.
