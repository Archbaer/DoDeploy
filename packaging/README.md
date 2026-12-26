# Rust CLI distribution

## Release assets

Every release publishes files under tag `v<version>` (for example `v0.6.0`) where `<version>` is `rust/Cargo.toml` version:

| Target | Asset |
| --- | --- |
| macOS arm64 | `dodeploy-v<version>-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `dodeploy-v<version>-x86_64-apple-darwin.tar.gz` |
| Linux x86_64 | `dodeploy-v<version>-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `dodeploy-v<version>-aarch64-unknown-linux-musl.tar.gz` |

Each tarball contains only executable `dodeploy`. Linux binaries use musl and have no glibc requirement. The release also carries `SHA256SUMS`, rendered `dodeploy.rb`, and build provenance attestations.

The npm wrapper package (`bin/dodeploy.js`) bundles the four binaries under `vendor/<target>/dodeploy` and selects the platform at runtime; it has no runtime dependencies.

## Workflow

`.github/workflows/release-rust.yml` runs on pushes of `v*` tags and on `workflow_dispatch` with optional `tag` input. The tag must equal `v<version>` from `rust/Cargo.toml`; `package.json` version must match too.

Build matrix:

- `macos-15` -> `aarch64-apple-darwin` (native)
- `macos-15-intel` -> `x86_64-apple-darwin` (native)
- `ubuntu-22.04` -> `x86_64-unknown-linux-musl` (via `cross`)
- `ubuntu-22.04` -> `aarch64-unknown-linux-musl` (via `cross`)

Build jobs have `contents: read`, `id-token: write`, `attestations: write`. The publish job has `contents: write`, `packages: write`, `id-token: write`.

Publish job: verifies all four assets, generates `SHA256SUMS`, renders `dodeploy.rb`, creates or updates the GitHub Release, uploads assets idempotently, stages binaries under `vendor/`, publishes the npm wrapper to npmjs attempting npm Trusted Publishing/OIDC first (with package-scoped `NPM_TOKEN` fallback while `npm/cli#9969` blocks immutable OIDC subjects) and to GitHub Packages, and optionally updates `Archbaer/homebrew-tap` when `HOMEBREW_TAP_TOKEN` is present.

### Homebrew tap

```sh
brew tap archbaer/tap
brew trust archbaer/tap   # Homebrew 7+ (skip on older Homebrew)
brew install dodeploy
```

`Archbaer/homebrew-tap` exists and `Formula/dodeploy.rb` is published for 0.5.0. If `HOMEBREW_TAP_TOKEN` is unset, the formula remains a GitHub Release asset and must be copied into the tap manually. The formula installs the prebuilt binary (`bin.install "dodeploy"`), tests `dodeploy --version`, and has no source-build fallback or bottles.

### Signing

macOS Developer ID signing/notarization is not wired; Linux binaries are unsigned. Integrity relies on SHA-256 checksums, GitHub artifact attestations, npm provenance, and release provenance.

## Install script

```sh
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh | sh
```

Options: `--version`, `--dir`, `--base-url`, `--no-modify-path`, `-h/--help`. Environment equivalents: `DODEPLOY_VERSION`, `DODEPLOY_BASE_URL`. Default install dir is `~/.local/bin`; script verifies SHA-256, installs atomically, never invokes `sudo`, and prints PATH guidance.
