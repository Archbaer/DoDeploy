# Local development

DoDeploy 0.5.0 is the Rust CLI in `rust/`. Node.js runs the npm wrapper, repository scripts, Biome, and the Vitest Terraform suite.

## Prerequisites

| Tool | Version / purpose |
| --- | --- |
| Node.js | `>=22.12` (`package.json` engines; CI covers 22.12.0 and 24). Required for npm wrapper, scripts, Biome, and Terraform tests. |
| npm | Uses `package-lock.json` with `npm ci`. |
| Rust | Stable toolchain; `rustfmt` and `clippy` for CI-equivalent checks. `rust/Cargo.lock` is locked. |
| Terraform | Exactly `1.9.8` for `npm run test:terraform`; not needed for unit tests or golden parity. Network access or provider cache needed for `terraform init`. |
| Python 3 | Present in strict Terraform CI verification environment. |
| cargo-deny | Optional locally; CI installs it to run `cargo deny check advisories bans sources licenses`. |
| cargo-llvm-cov | Optional locally for the coverage job; CI installs it with `llvm-tools-preview`. |

No cloud credentials are needed for local generation, Rust tests, golden parity, or mocked Terraform plans. Terraform `init/plan` of generated output from your own steps needs the relevant provider and credentials.

## Setup and common commands

```bash
npm ci
npm run check:versions
npm run ci
```

`npm run ci` runs `check:versions`, `check:engines`, and `lint`. It does not include Terraform tests, golden parity, or audit.

| npm script | What it does |
| --- | --- |
| `test:terraform` | `DODEPLOY_REQUIRE_TERRAFORM=1 vitest run --config vitest.terraform.config.mjs`; builds/spawns the Rust binary. |
| `test:golden` / `test:golden:rust` | `node scripts/golden-parity.mjs` (78 cases; requires release binary). |
| `bench` | `node scripts/bench.mjs`; requires release binary. |
| `lint` / `format` | `biome check .` / `biome format --write .`. |
| `check:versions` | Fails if any dependency spec is not exact `x.y.z`. |
| `check:engines` | Verifies declared minimum Node satisfies production dependency engines. |

A `lefthook.yml` pre-commit hook runs `npx biome ci .` when lefthook hooks are installed.

## Rust development

```bash
cd rust
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked            # currently 146 tests
cargo llvm-cov --locked --all-targets --fail-under-lines 80 --summary-only   # if cargo-llvm-cov is installed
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
(cd rust && cargo build --release --locked)
npm run test:golden          # 78 cases against frozen snapshots
npm run test:terraform       # Terraform 1.9.8; provider matrix or DODEPLOY_TEST_PROVIDER=aws
```

- Goldens live in `tests/golden/` and are frozen reviewed output. Changes require explicit maintainer review; `--filter <substring>` narrows a run.
- For local Terraform verification, install Terraform 1.9.8 exactly (`terraform version -json` must report `1.9.8`), ensure Python 3 is available, and allow provider downloads/cache. Optional `DODEPLOY_TEST_PROVIDER=aws|gcp|azure` narrows scenarios; `DODEPLOY_REQUIRE_TERRAFORM=1` is set by the script and required by the suite.
- The strict helper runs `fmt -check -diff -recursive`, `init -backend=false`, `validate -json`, and mocked `terraform test` plans with synthetic `TF_VAR_*` values. It does not deploy or use cloud credentials.
- More detail: [testing.md](testing.md).

## Benchmarks

```bash
(cd rust && cargo build --release --locked)
node scripts/bench.mjs --runs 10 --json
```

The script measures `--version` startup and small-fixture `generate` (temp output dir), reporting min/median/p95 in milliseconds with one warm-up run. It has no pass/fail threshold; CI runs an informational 3-run smoke check.

## Repository layout

| Path | Role |
| --- | --- |
| `rust/src/` | Rust CLI, including capabilities/NDJSON/MCP; `rust/Cargo.toml`, `rust/Cargo.lock`, `rust/deny.toml`. |
| `tests/` | Terraform Vitest tests (`.test.mjs`), Compose fixtures, golden corpus, Terraform helpers/scenarios. |
| `scripts/` | `golden-parity.mjs`, `bench.mjs`, exact-version and engines guards, AI CLI eval helper. |
| `bin/`, `packaging/`, `install.sh` | npm wrapper, Homebrew template/formula renderer, POSIX installer. |
| `.github/workflows/` | `ci.yml`, `release-rust.yml` (Rust release, npm wrapper, Homebrew formula). |
| `docs/` | Documentation (this directory). |

## Style and change discipline

- JavaScript/MJS formatting and lint via Biome; Rust via `cargo fmt` and `cargo clippy -D warnings`.
- npm dependency versions are exact; changing one requires updating `package-lock.json` and passing `check:versions`/`check:engines`.
- If output JSON or generated HCL changes intentionally, update goldens only after reviewing exact diffs and keep the Rust golden runner passing.
- Keep changes local-only: no cloud SDK/HTTP calls, no auto-provisioning, and no secrets in generated env blocks or fixtures beyond synthetic test sentinels.
- Do not edit `docs/rust-rewrite-plan.md` during feature work; the Rust cutover targets version 0.5.0 (not 1.0.0), while macOS signing/notarization and optional Homebrew tap automation remain caveats.
