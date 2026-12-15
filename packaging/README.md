# Rust CLI distribution

## Release assets

Every release publishes these files under the tag `v<version>` (for example `v0.3.2`), where `<version>` is the `version` in `rust/Cargo.toml`:

| Target | Asset |
| --- | --- |
| macOS arm64 | `dodeploy-v<version>-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `dodeploy-v<version>-x86_64-apple-darwin.tar.gz` |
| Linux x86_64 | `dodeploy-v<version>-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `dodeploy-v<version>-aarch64-unknown-linux-musl.tar.gz` |

Each tarball contains a single executable named `dodeploy`. Linux binaries are statically linked against musl, so they have no glibc version requirement. The release also carries:

- `SHA256SUMS` — SHA-256 hashes for the four tarballs in `sha256sum` format.
- `dodeploy.rb` — generated Homebrew formula pointing at the assets above.
- GitHub artifact attestations for each tarball, generated with `actions/attest-build-provenance`.

## Workflow

`.github/workflows/release-rust.yml` runs on:

- Pushes of `v*` tags.
- `workflow_dispatch` with an optional `tag` input (for example `v0.3.2`) to rebuild an existing tag's assets.

The tag must equal `v<version>` from `rust/Cargo.toml`. A dispatch with an empty `tag` checks out the selected ref, derives `v<version>`, and refuses to run if that tag already exists at a different commit; dispatch with an explicit `tag` to backfill an existing tag that contains `rust/Cargo.toml`. This workflow is independent of the TypeScript npm release workflow and uploads assets to an existing GitHub Release idempotently with `gh release upload --clobber`. Once Rust is the primary release, keep the tag and `rust/Cargo.toml` versions in lockstep.

Build matrix:

- `macos-15` → `aarch64-apple-darwin` (native)
- `macos-15-intel` → `x86_64-apple-darwin` (native)
- `ubuntu-22.04` → `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` (via `cross` in Docker)

Build jobs only get `contents: read`, `id-token: write`, and `attestations: write` for provenance. The publish job gets `contents: write`.

### Homebrew tap automation

The workflow always renders `dodeploy.rb` and attaches it to the GitHub Release. If the repository secret `HOMEBREW_TAP_TOKEN` is configured (a token with contents write access to `Archbaer/homebrew-tap`), the workflow also creates or updates `Formula/dodeploy.rb` there on branch `main`. Without the secret, copy the release's `dodeploy.rb` into the tap manually:

```sh
brew tap archbaer/tap
brew install dodeploy
```

The formula installs the prebuilt tarball (`bin.install "dodeploy"`) and tests `dodeploy --version`. It does not include a source-build fallback or Homebrew bottles in this first wave.

### Signing and notarization

There is no fake signing. macOS Developer ID signing and notarization are not wired because they require Apple secrets; add conditional signing/notarization steps using repository secrets before publicly announcing macOS downloads. Linux binaries are unsigned; checksum verification, GitHub artifact attestations, and GitHub Release provenance are the integrity mechanisms for now.

## Install script

```sh
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh | sh
```

Options:

- `--version VERSION` — install a specific release (default: latest GitHub Release, resolved from the `/releases/latest` redirect).
- `--dir DIR` — install directory (default: `~/.local/bin`).
- `--base-url URL` — base URL containing `SHA256SUMS` and the tarballs; requires a concrete version via `--version` or `DODEPLOY_VERSION`. Supports HTTP(S) and `file://` URLs. `DODEPLOY_BASE_URL` is the environment equivalent.
- `--no-modify-path` — do not append the install directory to the shell profile. Otherwise the script adds an `export PATH=...` line to `.zshrc`, `.bash_profile`/`.bashrc`, or `.profile` when the directory is not already on `PATH`.

`DODEPLOY_VERSION` defaults `--version`. The script detects OS and architecture, downloads `SHA256SUMS` and the matching tarball, verifies SHA-256 before extracting, installs atomically into the target directory, and never invokes `sudo`. Unsupported platforms, missing checksums, download failures, and checksum mismatches exit non-zero with an error message.
