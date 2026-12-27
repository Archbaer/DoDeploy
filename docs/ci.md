# CI and releases

Workflows live in `.github/workflows/`. CI validates the Rust CLI and generated Terraform; releases use the Rust release pipeline (`release-rust.yml`). Branch-protection settings are repository configuration outside the workflow files and are not asserted here.

## CI (`ci.yml`)

Triggers: pushes to `main`, pushes to integration branches named `cursor/integrate-*`, and pull requests. Top-level permission: `read-all`.

| Job | Environment | What it runs |
| --- | --- | --- |
| `quality` | Ubuntu, Node matrix `22.12.0` and `24` | `npm ci`; `node scripts/check-exact-versions.mjs`; `node scripts/check-engines.mjs`; `npx biome ci .`; `npx audit-ci --high`. |
| `terraform-verification` | Ubuntu, Node 24, stable Rust, Terraform `1.9.8`, matrix `aws`, `gcp`, `azure` (`fail-fast: false`) | `npm ci`; `cargo build --release --locked` in `rust/`; verify Terraform version is exactly 1.9.8 and Python 3 prints; warm/cache provider plugins (`TF_PLUGIN_CACHE_DIR`); `npx vitest run --config vitest.terraform.config.mjs`; upload `terraform-junit.xml` and `/tmp/dodeploy-*` evidence when available. Env sets `DODEPLOY_REQUIRE_TERRAFORM=1`, `DODEPLOY_TEST_PROVIDER`, `TF_IN_AUTOMATION=1`, `TF_INPUT=0`. |
| `rust` | Ubuntu, Node 22, stable Rust with `rustfmt`, `clippy` | In `rust/`: `cargo fmt --check`; `cargo clippy --all-targets --locked -- -D warnings`; `cargo test --locked` (272 tests); `cargo build --release --locked`; then root `node scripts/golden-parity.mjs --runner rust`; `node scripts/bench.mjs --runner rust --runs 3 --json`. |
| `rust-coverage` | Ubuntu, stable Rust with `llvm-tools-preview` | Installs `cargo-llvm-cov`; in `rust/`: `cargo llvm-cov --locked --all-targets --fail-under-lines 80 --summary-only` (local total ~83.5% lines). |
| `rust-security` | Ubuntu | Installs `cargo-deny`; in `rust/`: `cargo deny check advisories bans sources licenses` (config `rust/deny.toml`). |
| `scan` | Ubuntu | OSV scanner action v2.7.1 with `--lockfile=package-lock.json --lockfile=rust/Cargo.lock --recursive ./`. |

The quality job runs `npx audit-ci --high` but does not run Terraform verification or golden parity. Golden checks are available locally via `npm run test:golden`; CI runs the Rust golden runner in the `rust` job, covering all 78 cases against the frozen corpus. The `rust-coverage` job gates total Rust line coverage at 80%; local baseline is ~83.5%.

Provider plugin cache key uses `hashFiles('tests/terraform/locks/**')` (directory may be empty); Terraform verification tests generate filesets and run strict fmt/init/validate/mocked test plan (see [testing.md](testing.md)).

### `release-rust.yml` — Rust release and npm wrapper (primary distribution)

Triggers: pushes of tags matching `v*`, or `workflow_dispatch` with optional `tag` input (for example `v0.6.0`). `permissions: contents: read` at workflow level.

`prepare` job:

- Reads version from `rust/Cargo.toml` `[package]`, validates characters.
- Tag defaults to `v<version>` when dispatch `tag` is omitted; explicit tag must equal `v<version>` or the run fails.
- Checks out the provided ref; records SHA; queries origin tags and refuses if that tag already points at a different commit (dispatch explicit tag allows backfilling assets for an existing tag).
- Verifies `package.json` version matches `rust/Cargo.toml` version.

`build` job matrix:

| Runner | Target | Build | Smoke `--version` |
| --- | --- | --- | --- |
| `macos-26` | `aarch64-apple-darwin` | native `cargo build --release --locked --target` | yes |
| `macos-15-intel` | `x86_64-apple-darwin` | native | yes |
| `ubuntu-22.04` | `x86_64-unknown-linux-musl` | `cross build --release --locked --target` (Docker) | yes |
| `ubuntu-22.04` | `aarch64-unknown-linux-musl` | `cross build` | no |

Each build job packages a tarball `dodeploy-v<version>-<target>.tar.gz` containing only executable `dodeploy`, verifies the archive entry list, attests build provenance (`actions/attest-build-provenance`), and uploads an artifact. Permissions for build jobs: `contents: read`, `id-token: write`, `attestations: write`.

`release` job (`contents: write`, `packages: write`, `id-token: write`):

- Downloads all build artifacts into `dist/`, verifies all four expected assets exist, generates `SHA256SUMS` (`sha256sum dodeploy-v<version>-*.tar.gz`).
- Renders `dist/dodeploy.rb` with `node packaging/render-homebrew-formula.mjs --version <version> --checksums dist/SHA256SUMS --output dist/dodeploy.rb`.
- Creates the GitHub Release if absent (`gh release create <tag> --target <sha> --generate-notes`) and uploads tarballs, `SHA256SUMS`, `dodeploy.rb` with `--clobber`.
- Stages the four platform binaries under `vendor/<target>/dodeploy`, publishes the npm wrapper package `@archbaer/dodeploy@<version>` to npmjs (`--provenance --access public`, skips existing) and GitHub Packages (skips existing). Independent npm, GitHub Packages, and Homebrew steps run after a prior step failure unless the job is cancelled. npmjs publishing attempts npm Trusted Publishing over GitHub OIDC (`id-token: write`) first, then falls back to package-scoped `NPM_TOKEN` while npm rejects immutable GitHub OIDC subjects (`npm/cli#9969`).
- Optional Homebrew tap update: if secret `HOMEBREW_TAP_TOKEN` is set, creates/updates `Formula/dodeploy.rb` in `Archbaer/homebrew-tap` on `main` (skips if content already identical). If unset, logs that the tap update is skipped; the formula remains on the release and tap can be updated manually.

Current release: **0.6.0** is published through [GitHub Releases](https://github.com/Archbaer/DoDeploy/releases/tag/v0.6.0), npm (`@archbaer/dodeploy@0.6.0`, `latest`), GitHub Packages, and `Archbaer/homebrew-tap`. All four platform binaries are built before publication, including Apple Silicon on `macos-26`. The TypeScript CLI/oracle and old release workflow have been retired. npm Trusted Publishing/OIDC is configured; the package-scoped `NPM_TOKEN` fallback is retained while npm rejects immutable GitHub OIDC subjects for repositories created after 2026-07-15 (`npm/cli#9969`). macOS Developer ID signing/notarization is still not wired and Linux binaries are unsigned. Release integrity uses checksums, attestations, npm provenance, and GitHub Actions provenance; see [install.md](install.md) and [security.md](security.md).

## Other repository automation

- No automated dependency bot: Dependabot is not configured; dependency updates remain manual and pinned so release dates and behavior stay controlled.
- `lefthook.yml`: pre-commit `npx biome ci .`.
- Scripts used by CI/local: `scripts/check-exact-versions.mjs`, `scripts/check-engines.mjs`, `scripts/golden-parity.mjs`, `scripts/bench.mjs`, `scripts/eval-ai-cli.mjs`, `packaging/render-homebrew-formula.mjs`.

## Secrets

| Secret / token | Used by | Notes |
| --- | --- | --- |
| `NPM_TOKEN` | `release-rust.yml` | Fallback publish token retained while npm cannot read immutable GitHub OIDC subjects (`npm/cli#9969`); package-scoped granular token with Bypass 2FA. Remove once OIDC works. |
| `HOMEBREW_TAP_TOKEN` | `release-rust.yml` | Optional; used to publish the 0.6.0 formula; contents write to `Archbaer/homebrew-tap`; skips tap update when absent. |
| `github.token` | `release-rust.yml` | Automatic scoped token for GitHub Release and GitHub Packages; contents/packages write only on publish/release jobs. |

npmjs publishing attempts npm Trusted Publishing over GitHub OIDC (`id-token: write`) configured on the npm package, with package-scoped `NPM_TOKEN` fallback while `npm/cli#9969` rejects immutable OIDC subjects. No workflow prints secret values. Keep `HOMEBREW_TAP_TOKEN` minimal-scope; remove `NPM_TOKEN` and revoke legacy bypass-2FA tokens after npm fixes OIDC and trusted publishing succeeds.

