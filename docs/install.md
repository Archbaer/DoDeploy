# Install

Two implementations are present during the rewrite:

| Path | Status | Install |
| --- | --- | --- |
| Rust `rust/` | Primary implementation | Build from source today |
| TypeScript `@archbaer/dodeploy` 0.3.2 | Parity oracle / tests; npm-published | `npx` or npm install |
| Rust release assets | Workflow/template present; release/cutover pending | `install.sh` / Homebrew after assets exist |

DoDeploy analyzes and generates locally. Node.js, Rust, and Terraform are only required for the parts you run: Terraform is needed to initialize and plan the generated HCL, not to analyze or generate it.

## TypeScript oracle CLI (v0.3.2)

Requires Node.js 22.12 or later. Retained as the parity oracle while Rust distribution cutover is pending.

```bash
npx @archbaer/dodeploy --version
npx @archbaer/dodeploy doctor docker-compose.yaml
npx @archbaer/dodeploy analyze docker-compose.yaml --provider aws
npx @archbaer/dodeploy generate docker-compose.yaml --provider aws --no-interview
```

For repeated use, install globally:

```bash
npm install -g @archbaer/dodeploy
dodeploy --version
```

The npm CLI exposes `analyze`, `generate`, and `doctor`. It is published through the repository's existing `.github/workflows/release.yml` workflow on successful CI runs to `main` (npm with provenance, GitHub Packages, and a GitHub Release).

## Rust from source (primary)

Requires a stable Rust toolchain (`rustfmt` and `clippy` for checks).

```bash
(cd rust && cargo build --release --locked)
rust/target/release/dodeploy --version
rust/target/release/dodeploy capabilities --json
```

The release binary is `rust/target/release/dodeploy`. Use `rust/target/debug/dodeploy` for a faster debug build. The Rust CLI is the primary implementation and adds `capabilities`, `--spec`, `--preview`, `--protocol ndjson`, and `mcp`.

### Running Terraform on generated output

DoDeploy does not run Terraform or configure provider credentials. To plan generated files:

```bash
cd dodeploy-infra
terraform init
terraform plan
```

Generated configurations target Terraform providers `hashicorp/aws ~> 5.0`, `hashicorp/google ~> 6.0`, or `hashicorp/azurerm ~> 4.0`. CI verifies generation with Terraform 1.9.8; the Terraform CLI and provider network access are supplied by you.

## Rust release assets (pending release/cutover)

`.github/workflows/release-rust.yml` builds and publishes four archives when triggered by a `v*` tag or `workflow_dispatch`; the tag must equal `v<version>` from `rust/Cargo.toml`.

| Platform | Target | Release asset |
| --- | --- | --- |
| macOS arm64 | `aarch64-apple-darwin` | `dodeploy-v<version>-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `x86_64-apple-darwin` | `dodeploy-v<version>-x86_64-apple-darwin.tar.gz` |
| Linux x86_64 | `x86_64-unknown-linux-musl` | `dodeploy-v<version>-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `aarch64-unknown-linux-musl` | `dodeploy-v<version>-aarch64-unknown-linux-musl.tar.gz` |

Each tarball contains one executable named `dodeploy`. Linux binaries use musl and have no glibc dependency. The GitHub Release also holds `SHA256SUMS`, rendered Homebrew formula `dodeploy.rb`, and artifact provenance attestations. Windows is not a published target.

> **Caveat:** Rust release publication and CLI cutover are pending. The installer and Homebrew commands below resolve the GitHub Release assets; until a release includes those assets they will fail or serve a release without a Rust binary. The TypeScript npm package remains the currently published binary path.

### POSIX installer (`install.sh`)

```bash
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh | sh
```

Default behavior: resolves the latest GitHub Release, detects macOS/Linux and arm64/x86_64, downloads `SHA256SUMS` and the matching tarball, verifies SHA-256 before extracting, installs atomically to `~/.local/bin`, and appends a PATH export to the appropriate shell profile if needed. It never invokes `sudo`; the install directory must be writable.

Pass options through `sh -s --` when piping:

```bash
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh \
  | sh -s -- --version 0.3.2 --dir "$HOME/bin" --no-modify-path
```

| Option | Environment | Effect |
| --- | --- | --- |
| `--version VERSION` | `DODEPLOY_VERSION` | Install a specific version; leading `v` optional. Default: latest GitHub Release. |
| `--dir DIR` | — | Install directory; default `$HOME/.local/bin`. Relative paths resolve against the current directory. |
| `--base-url URL` | `DODEPLOY_BASE_URL` | Base URL containing `SHA256SUMS` and tarballs, for mirrors/tests (HTTP(S) or `file://`). Requires a concrete version. |
| `--no-modify-path` | — | Do not edit shell profile; prints the PATH export instead. |
| `-h`, `--help` | — | Usage. |

The script requires `curl`, `tar`, and one of `sha256sum`, `shasum`, or `openssl`. Missing checksums, unsupported platforms, non-writable directories, download failures, and checksum mismatches exit non-zero. SHA-256 verification detects corrupted or modified downloads but `SHA256SUMS` is fetched from the same release origin; GitHub artifact attestations provide additional provenance if verified separately.

### Homebrew

The rendered formula (`dodeploy.rb` on the GitHub Release) installs the prebuilt tarball for macOS/Linux arm64/x86_64 and tests `dodeploy --version`. It has no source-build fallback and no Homebrew bottles.

```bash
brew tap archbaer/tap
brew install dodeploy
```

`release-rust.yml` updates `Archbaer/homebrew-tap` (`Formula/dodeploy.rb` on `main`) only if `HOMEBREW_TAP_TOKEN` is configured; without that secret it skips the tap update and leaves the formula as a release asset. Copy `dodeploy.rb` into the tap manually if needed. A rendered formula in a release asset does not mean the tap is published.

### Signing caveats

- macOS Developer ID signing and notarization are **not wired**. Expect Gatekeeper friction until Apple signing secrets and conditional signing/notarization steps are added.
- Linux binaries are unsigned. Checksums, GitHub artifact attestations, and release provenance are the current integrity mechanisms.
- The release workflow grants build jobs `contents: read`, `id-token: write`, and `attestations: write`; only the publish job has `contents: write`.
- After Rust becomes the primary release, keep the Git tag and `rust/Cargo.toml` version in lockstep; the workflow refuses mismatches and tags pointing at another commit.

## Troubleshooting

| Symptom | Cause / fix |
| --- | --- |
| `interactive interview requires a terminal` | Plain `generate` needs a TTY. Use `--no-interview --provider ...` for Compose, `--spec`, or `--protocol ndjson`. |
| `--json requires --no-interview` | Plain JSON envelope cannot be combined with an interactive interview. Add `--no-interview` (and provider for Compose) or use `--protocol ndjson --json`. |
| Installer says no checksum for asset | The release lacks `SHA256SUMS` or an asset for the detected target/platform; unsupported OS/arch exits with a message. |
| `terraform` missing in `doctor` | Advisory only; generation works, but install Terraform to initialize/plan HCL. |
| Homebrew formula not found | Tap update is pending or `HOMEBREW_TAP_TOKEN` was not configured; use the release asset or source build. |
