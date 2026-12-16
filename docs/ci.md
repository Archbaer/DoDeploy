# CI and releases

Workflows live in `.github/workflows/`. CI validates both implementations (Rust primary, TS oracle) and generated Terraform; releases remain split between the pending Rust asset path and the currently published TypeScript npm path. Branch-protection settings are repository configuration outside the workflow files and are not asserted here.

## CI (`ci.yml`)

Triggers: pushes to `main` and pull requests. Top-level permission: `read-all`.

| Job | Environment | What it runs |
| --- | --- | --- |
| `quality` | Ubuntu, Node matrix `22.12.0` and `24` | `npm ci`; `node scripts/check-exact-versions.mjs`; `node scripts/check-engines.mjs`; `npx biome ci .`; `npx tsc --noEmit`; `npx vitest run --coverage`; `npm run build`; `node dist/bin.js --help`; `npx audit-ci --high`. |
| `terraform-verification` | Ubuntu, Node 24, Terraform `1.9.8`, matrix `aws`, `gcp`, `azure` (`fail-fast: false`) | `npm ci`; `npm run build`; verify Terraform version is exactly 1.9.8 and Python 3 prints; warm/cache provider plugins (`TF_PLUGIN_CACHE_DIR`); `npx vitest run --config vitest.terraform.config.ts`; upload `terraform-junit.xml` and `/tmp/dodeploy-*` evidence when available. Env sets `DODEPLOY_REQUIRE_TERRAFORM=1`, `DODEPLOY_TEST_PROVIDER`, `TF_IN_AUTOMATION=1`, `TF_INPUT=0`. |
| `rust` | Ubuntu, Node 22, stable Rust with `rustfmt`, `clippy` | In `rust/`: `cargo fmt --check`; `cargo clippy --all-targets --locked -- -D warnings`; `cargo test --locked` (111 tests); `cargo build --release --locked`; then root `node scripts/golden-parity.mjs --runner rust`. |
| `rust-security` | Ubuntu | Installs `cargo-deny`; in `rust/`: `cargo deny check advisories bans sources licenses` (config `rust/deny.toml`). |
| `scan` | Ubuntu | OSV scanner action v2.6.0 with `--lockfile=package-lock.json --lockfile=rust/Cargo.lock --recursive ./`. |

The quality job runs `npx audit-ci --high` but does not run Terraform verification or golden parity. TS golden checks are available locally via `npm run test:golden`; CI runs the Rust golden runner in the `rust` job, covering all 78 cases against the shared corpus.

Provider plugin cache key uses `hashFiles('tests/terraform/locks/**')` (directory may be empty); Terraform verification tests generate filesets and run strict fmt/init/validate/mocked test plan (see [testing.md](testing.md)).

### `release.yml` — TypeScript npm release (shipped)

Trigger: `workflow_run` on `ci` `completed` for branch `main`, only when conclusion is `success`.

1. Checks out the CI run's head commit.
2. Reads `package.json` version and computes tag `v<version>`.
3. Node 22 + Terraform 1.9.8; `npm ci`; runs `npm run ci && npm run test:terraform`.
4. Publishes to npm with `--provenance --access public` only if that version is absent (`NPM_TOKEN` secret).
5. Publishes to GitHub Packages only if that version is absent there (automatic token, Node configured for `npm.pkg.github.com` scope `@archbaer`).
6. Creates a GitHub Release `v<version>` targeting the CI commit if it does not already exist (auto-generated notes).

This is the current shipped release path for `@archbaer/dodeploy` 0.3.2. It runs on `main` CI success, not on Git tags.

### `release-rust.yml` — Rust assets (pending release/cutover)

Triggers: pushes of tags matching `v*`, or `workflow_dispatch` with optional `tag` input (for example `v0.3.2`). `permissions: contents: read` at workflow level.

`prepare` job:

- Reads version from `rust/Cargo.toml` `[package]`, validates characters.
- Tag defaults to `v<version>` when dispatch `tag` is omitted; explicit tag must equal `v<version>` or the run fails.
- Checks out the provided ref; records SHA; queries origin tags and refuses if that tag already points at a different commit (dispatch explicit tag allows backfilling assets for an existing tag).

`build` job matrix:

| Runner | Target | Build | Smoke `--version` |
| --- | --- | --- | --- |
| `macos-15` | `aarch64-apple-darwin` | native `cargo build --release --locked --target` | yes |
| `macos-15-intel` | `x86_64-apple-darwin` | native | yes |
| `ubuntu-22.04` | `x86_64-unknown-linux-musl` | `cross build --release --locked --target` (Docker) | yes |
| `ubuntu-22.04` | `aarch64-unknown-linux-musl` | `cross build` | no |

Each build job packages a tarball `dodeploy-v<version>-<target>.tar.gz` containing only executable `dodeploy`, verifies the archive entry list, attests build provenance (`actions/attest-build-provenance`), and uploads an artifact. Permissions for build jobs: `contents: read`, `id-token: write`, `attestations: write`.

`release` job (`contents: write`):

- Downloads all build artifacts into `dist/`, verifies all four expected assets exist, generates `SHA256SUMS` (`sha256sum dodeploy-v<version>-*.tar.gz`).
- Renders `dist/dodeploy.rb` with `node packaging/render-homebrew-formula.mjs --version <version> --checksums dist/SHA256SUMS --output dist/dodeploy.rb`.
- Creates the GitHub Release if absent (`gh release create <tag> --target <sha> --generate-notes`) and uploads tarballs, `SHA256SUMS`, `dodeploy.rb` with `--clobber`.
- Optional Homebrew tap update: if secret `HOMEBREW_TAP_TOKEN` is set, creates/updates `Formula/dodeploy.rb` in `Archbaer/homebrew-tap` on `main` (skips if content already identical). If unset, logs that the tap update is skipped and exits successfully; the formula remains on the release.

Caveats: this workflow is defined but Rust is not yet cut over; release assets/tap publication are pending. There is no macOS Developer ID signing/notarization and Linux binaries are unsigned. Release integrity uses checksums, attestations, and provenance; see [install.md](install.md) and [security.md](security.md).

## Other repository automation

- No automated dependency bot: Dependabot is not configured; dependency updates remain manual and pinned so release dates and behavior stay controlled.
- `lefthook.yml`: pre-commit `npx biome ci .` and `npx tsc --noEmit`.
- Scripts used by CI/local: `scripts/check-exact-versions.mjs`, `scripts/check-engines.mjs`, `scripts/golden-parity.mjs`, `scripts/bench.mjs`, `scripts/eval-ai-cli.mjs`, `packaging/render-homebrew-formula.mjs`.

## Secrets

| Secret / token | Used by | Notes |
| --- | --- | --- |
| `NPM_TOKEN` | `release.yml` | npm publish auth. |
| `HOMEBREW_TAP_TOKEN` | `release-rust.yml` | Optional; contents write to `Archbaer/homebrew-tap`. Skips tap update when absent. |
| `github.token` | both release workflows | Automatic scoped token; contents write only on publish/release jobs. |

No workflow prints secret values. Keep `HOMEBREW_TAP_TOKEN` minimal-scope and rotate `NPM_TOKEN` as needed.
