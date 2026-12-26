# Install

DoDeploy 0.6.0 is the Rust CLI package version. Install with Homebrew, the POSIX installer, the npm wrapper, or from source. The previously published release is `v0.5.0`; until 0.6.0 is published, build 0.6.0 from source. See [Upgrading to 0.6.0](upgrading-to-0.6.0.md) before regenerating an existing deployment.

| Channel | Command / artifact |
| --- | --- |
| Homebrew | `brew tap archbaer/tap && brew trust archbaer/tap && brew install dodeploy` |
| Curl installer | `curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh \| sh` |
| npm wrapper | `npx @archbaer/dodeploy@latest` or `npm install -g @archbaer/dodeploy` |
| GitHub Release assets | `dodeploy-v0.6.0-<target>.tar.gz`, `SHA256SUMS`, `dodeploy.rb` on tag `v0.6.0` |
| Source | `cargo build --release --locked` in `rust/` |

The npm package bundles native binaries for macOS arm64/x86_64 and Linux x64/arm64 (musl); the JS entrypoint only selects and executes the platform binary. No Node runtime is used by the `dodeploy` binary itself.

## Homebrew

```bash
brew tap archbaer/tap
brew trust archbaer/tap   # Homebrew 7+; skip on older Homebrew
brew install dodeploy
dodeploy --version
```

The formula installs the prebuilt tarball from the matching GitHub Release. It has no source-build fallback or bottles. Homebrew 7+ refuses untrusted third-party taps by default: run `brew trust archbaer/tap` before install; older Homebrew can skip it. `release-rust.yml` updates `Archbaer/homebrew-tap` automatically when `HOMEBREW_TAP_TOKEN` is configured; 0.5.0 formula is published. Otherwise copy `dodeploy.rb` from the release into the tap manually.

## POSIX installer (`install.sh`)

```bash
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh | sh
```

Default behavior: resolves the latest GitHub Release, detects macOS/Linux and arm64/x86_64, downloads `SHA256SUMS` and the matching tarball, verifies SHA-256 before extracting, installs atomically to `~/.local/bin`, and appends a PATH export to the appropriate shell profile if needed. It never invokes `sudo`; the install directory must be writable.

Pass options through `sh -s --` when piping:

```bash
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh \
  | sh -s -- --version 0.6.0 --dir "$HOME/bin" --no-modify-path
```

| Option | Environment | Effect |
| --- | --- | --- |
| `--version VERSION` | `DODEPLOY_VERSION` | Install a specific version; leading `v` optional. Default: latest GitHub Release. |
| `--dir DIR` | — | Install directory; default `$HOME/.local/bin`. Relative paths resolve against the current directory. |
| `--base-url URL` | `DODEPLOY_BASE_URL` | Base URL containing `SHA256SUMS` and tarballs, for mirrors/tests (HTTP(S) or `file://`). Requires a concrete version. |
| `--no-modify-path` | — | Do not edit shell profile; prints the PATH export instead. |
| `-h`, `--help` | — | Usage. |

The script requires `curl`, `tar`, and one of `sha256sum`, `shasum`, or `openssl`. Missing checksums, unsupported platforms, non-writable directories, download failures, and checksum mismatches exit non-zero. SHA-256 verification detects corrupted or modified downloads, but `SHA256SUMS` comes from the same release origin; verify GitHub artifact attestations separately for stronger provenance.

## npm wrapper

```bash
npx @archbaer/dodeploy@latest doctor docker-compose.yaml
npx @archbaer/dodeploy@latest analyze docker-compose.yaml --provider aws
npx @archbaer/dodeploy@latest generate docker-compose.yaml --provider aws --no-interview
```

For a persistent command:

```bash
npm install -g @archbaer/dodeploy
dodeploy --version
```

The Rust wrapper package `@archbaer/dodeploy@0.6.0` wraps the Rust binaries (`bin/dodeploy.js` selects `vendor/<target>/dodeploy`); it has no runtime npm dependencies. `0.5.0` published to npmjs as `latest` with provenance using the package-scoped `NPM_TOKEN` fallback while npm rejects immutable GitHub OIDC subjects (npm/cli#9969); Trusted Publishing/OIDC remains configured for future releases, and GitHub Packages uses the workflow token. Old `0.3.2` remains addressable by explicit version.

## Rust from source

Requires a stable Rust toolchain (`rustfmt` and `clippy` for checks).

```bash
(cd rust && cargo build --release --locked)
rust/target/release/dodeploy --version
rust/target/release/dodeploy capabilities --json
```

The release binary is `rust/target/release/dodeploy`. Use `rust/target/debug/dodeploy` for a faster debug build. Rust is the only implementation.

## Release assets

`.github/workflows/release-rust.yml` builds and publishes four archives when triggered by a `v*` tag or `workflow_dispatch`; the tag must equal `v<version>` from `rust/Cargo.toml`, and `package.json` must match the same version.

| Platform | Target | Release asset |
| --- | --- | --- |
| macOS arm64 | `aarch64-apple-darwin` | `dodeploy-v<version>-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `x86_64-apple-darwin` | `dodeploy-v<version>-x86_64-apple-darwin.tar.gz` |
| Linux x86_64 | `x86_64-unknown-linux-musl` | `dodeploy-v<version>-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `aarch64-unknown-linux-musl` | `dodeploy-v<version>-aarch64-unknown-linux-musl.tar.gz` |

Each tarball contains one executable named `dodeploy`. Linux binaries use musl and have no glibc dependency. The GitHub Release also holds `SHA256SUMS`, rendered Homebrew formula `dodeploy.rb`, and artifact provenance attestations. Windows is not a published target.

## Running Terraform on generated output

DoDeploy does not run Terraform or configure provider credentials. To plan generated files:

```bash
cd dodeploy-infra
terraform init
terraform plan
```

Generated configurations target Terraform providers `hashicorp/aws ~> 5.0`, `hashicorp/google ~> 6.0`, or `hashicorp/azurerm ~> 4.0`. CI verifies generation with Terraform 1.9.8; the Terraform CLI and provider network access are supplied by you.

## Signing caveats

- macOS Developer ID signing and notarization are **not wired**. Expect Gatekeeper friction until Apple signing secrets and conditional signing/notarization steps are added.
- Linux binaries are unsigned. Checksums, GitHub artifact attestations, release provenance, and npm provenance are the current integrity mechanisms.
- The release workflow grants build jobs `contents: read`, `id-token: write`, and `attestations: write`; the publish job gets `contents: write`, `packages: write`, and `id-token: write` for attestations/npm provenance.

## Troubleshooting

| Symptom | Cause / fix |
| --- | --- |
| `interactive interview requires a terminal` | Plain `generate` needs a TTY. Use `--no-interview --provider ...` for Compose, `--spec`, or `--protocol ndjson`. |
| `--json requires --no-interview` | Plain JSON envelope cannot be combined with an interactive interview. Add `--no-interview` (and provider for Compose) or use `--protocol ndjson --json`. |
| Installer says no checksum for asset | The release lacks `SHA256SUMS` or an asset for the detected target/platform; unsupported OS/arch exits with a message. |
| `terraform` missing in `doctor` | Advisory only; generation works, but install Terraform to initialize/plan HCL. |
| Homebrew formula not found | Tap update requires `HOMEBREW_TAP_TOKEN` (configured for 0.5.0); use the release asset (`dodeploy.rb`) or the installer/npm wrapper. |
| Homebrew 7 refuses tap | Run `brew trust archbaer/tap`, then install again. |
