# Security model

DoDeploy is a local generator and analyzer. Its security-relevant properties are: no cloud mutations, explicit handling of secrets, conservative generated defaults, reproducible supply chain, and verified release artifacts. Many generated resources are incomplete starters; review is mandatory.

## Scope and trust boundaries

- Analysis, interviews, rendering, golden tests, and mocked Terraform plans run locally. The runtime code contains no cloud API clients or HTTP calls.
- DoDeploy does not validate or store cloud credentials, does not call cloud APIs, and does not run `terraform init/plan/apply` itself. `doctor` invokes local `terraform version` only to report availability.
- The MCP server (`dodeploy mcp`) reads stdin lines and invokes the same local capability/analyze/generate/doctor code. It runs with the invoking user's filesystem permissions. Treat it as a local tool: do not expose stdio to untrusted clients, and constrain output paths supplied as `out`.
- The POSIX installer and release workflows contact GitHub. Terraform CLI/provider downloads and state management are outside DoDeploy.

## Secret handling

Compose/interview/spec secrets are represented as **key names** in `ComputeUnit.secrets` plus normal env values in the IR. The current key heuristic marks env keys containing `PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, or `CRED` (case-insensitive).

- Renderers omit env entries whose key is in `secrets` from all generated environment blocks (Fargate task definitions, EC2 docker commands, App Runner runtime env, Cloud Run env, Container Apps env).
- Each secret key produces a `TODO(dodeploy)` note and a render diagnostic telling the user to wire the provider secret mechanism manually. No Secrets Manager, Secret Manager, or Key Vault resource is generated yet.
- Secret **values** are not intentionally emitted into HCL. Rust provider tests under `rust/src/providers/*/tests.rs` check sentinel secret values are absent and that service/secret names cannot break out of TODO comments (escaped with JSON/HCL quoting). Names in comments are escaped; labels are sanitized to Terraform labels.
- Non-secret env values are inlined into generated HCL, and preview/JSON results contain rendered files. Do not put secret values in env/specs that you share, log, or send to an LLM; use `secrets` keys and provide values outside DoDeploy.
- Generated `variable "db_password"` is `sensitive = true` with no default. Managed databases use `var.db_password`. This variable is declared on every provider even when no DB is present; set it via `TF_VAR_db_password` or a secrets backend, never hard-code it.
- Terraform state will contain sensitive values (including generated passwords) after apply; secure remote state/backend and do not commit state files (DoDeploy does not create a backend).

## Generated Terraform defaults

These are starter defaults, not a guarantee of production security:

| Area | Implemented default | Caveat |
| --- | --- | --- |
| AWS RDS/DocumentDB/ElastiCache subnet groups | Private subnets; RDS `publicly_accessible = false` | Security group rules depend on IR dependency edges; database admin password is Terraform variable; storage/backup/encryption/KMS not configured. |
| AWS S3 | Bucket + all four S3 public access blocks true | No encryption/versioning/lifecycle/bucket policy or CloudFront; bucket name is deterministic project-name derived. |
| AWS ALB/EC2 | Public-port ingress opens intended public host ports to `0.0.0.0/0`; ALB assumes HTTP (comment in HCL) | Configure TLS/certificates/WAF; EC2 box is a public-IP `t3.small` with Docker and no HA/hardening; single point of failure. |
| GCP Cloud SQL | `ipv4_enabled = false`, private network/peering | Root password variable; backups/HA/flags not configured. |
| GCP Cloud Run / GCS | Non-web services internal-only ingress; web exposes first public TCP port; GCS uniform bucket-level access | No Cloud CDN/IAM policy/Secret Manager wiring; extra public ports warn/TODO. |
| Azure storage/Redis | Blob containers private; Redis non-SSL port disabled | Storage account LRS only, no network restriction/encryption policy; Container Apps environment not VNet-integrated. |
| Azure Flexible Server | SQL admin `dodeploy` + `var.db_password`, `B_Standard_B1ms` | Leading TODO + warning: firewall rules, delegated subnet/private DNS, Container Apps VNet integration must be configured manually. |
| Stateful/volumes/registries/secrets | Not emitted; warnings + TODO | Never assume a recommendation means the resource or security control exists. |

No provider lock/hashes are generated; Terraform initializes against the provider constraints (`~>` minor ranges) and your registry. Review generated resource details and run `terraform plan` before applying.

## Supply-chain controls

| Control | Where / behavior |
| --- | --- |
| Locked npm install | `npm ci` from `package-lock.json`; CI matrix Node 22.12.0 and 24. |
| Exact dependency versions | `scripts/check-exact-versions.mjs` rejects non-`x.y.z` specs; `scripts/check-engines.mjs` verifies declared Node engine satisfies production dependency engines. |
| npm vulnerability audit | Quality job runs `npx audit-ci --high`. |
| Locked Rust builds | CI uses `cargo test --locked`, `cargo clippy --all-targets --locked`, `cargo build --release --locked`; `rust/Cargo.lock` is committed. |
| Cargo deny | `rust/deny.toml`: deny yanked advisories, deny unknown registries/git sources, allow-list licenses, warn multiple crate versions; CI runs `cargo deny check advisories bans sources licenses`. |
| OSV scan | CI `scan` job runs OSV scanner v2.6.0 on `package-lock.json`, `rust/Cargo.lock`, and recursive `./`. |
| Dependency updates | No automated dependency bot (Dependabot removed); updates are manual, pinned, and reviewed together with lockfile diffs. |
| Database hint redaction | Missing-database recommendations detect connection URL schemes and redact userinfo/query/fragment before emitting rationale (`scheme://***@host/path`). |
| MCP spec temp file | MCP temp specs use `tempfile` (`0600` on Unix) with RAII cleanup and UTF-8 path validation; temp files are removed on normal/error/drop paths. |
| CI quality gates | Biome format/lint, `tsc --noEmit`, Vitest coverage 80% thresholds, build, CLI `--help` smoke, Rust fmt/clippy/tests/release build/golden parity, strict Terraform fmt/init/validate/mock plan. |
| Read-only default permissions | `ci.yml` sets `permissions: read-all`. `release-rust.yml` grants build jobs minimal permissions plus provenance attestation permissions; only the publish job gets `contents: write`. |

## Release and installer integrity

### Rust release (primary distribution)

`.github/workflows/release-rust.yml` is the only release workflow; the former TypeScript npm release workflow was removed at cutover.

- Tag must equal `v<version>` from `rust/Cargo.toml` and `package.json` must match; workflow refuses mismatches and refuses an existing tag pointing at a different commit.
- Build jobs run with `contents: read`, `id-token: write`, `attestations: write`, build locked release for four targets (macOS native; Linux musl via `cross`), verify `dodeploy --version` on smoke-enabled targets, package single-binary tarballs, and attach build provenance via `actions/attest-build-provenance`.
- Publish job (`contents: write`, `packages: write`, `id-token: write`) generates `SHA256SUMS`, renders the Homebrew formula (`packaging/render-homebrew-formula.mjs`), creates/updates the GitHub Release, uploads assets idempotently with `gh release upload --clobber`, stages the four built binaries under `vendor/<target>/dodeploy`, and publishes the npm wrapper `@archbaer/dodeploy@<version>` to npmjs (`--provenance --access public`) attempting npm Trusted Publishing/OIDC first, with a package-scoped `NPM_TOKEN` fallback while npm rejects immutable OIDC subjects (`npm/cli#9969`), and to GitHub Packages with the workflow token. The wrapper has no runtime npm dependencies.
- Homebrew tap update uses optional secret `HOMEBREW_TAP_TOKEN` with contents write access to `Archbaer/homebrew-tap`; `v0.5.0` `Formula/dodeploy.rb` is published to the tap. Without the secret it skips the tap update; the formula stays a release asset and can be copied into the tap manually. No secret values are printed.

Installer (`install.sh`): downloads over HTTPS from GitHub Releases or a supplied base URL, requires a valid 64-hex SHA-256 entry in `SHA256SUMS` for the exact asset, verifies with `sha256sum`, `shasum -a 256`, or `openssl dgst -sha256`, extracts only `dodeploy`, checks target directory is writable, copies to a temp file then `mv -f` into place, and never invokes `sudo`. It optionally appends a PATH line to `.zshrc`/profile unless `--no-modify-path`. Missing/empty checksums, unsupported OS/arch, non-writable directories, and checksum mismatch fail non-zero.

Caveats:

- Checksums and tarballs come from the same release origin (GitHub); use GitHub artifact attestations/provenance verification for stronger supply-chain assurance. TLS/GitHub account security is part of the trust boundary.
- **macOS Developer ID signing and notarization are not wired.** Linux binaries are unsigned. Expect Gatekeeper friction on macOS until conditional signing steps and secrets are added.
- Rust release assets, npm 0.5.0, and the Homebrew tap formula are published (`v0.5.0` GitHub Release assets are live). Homebrew formula installation on Homebrew 7+ requires `brew trust archbaer/tap`. Do not claim Apple signing/notarization.

## Invariants to preserve when changing code

1. No cloud API calls, credential reads, or automatic provisioning in runtime code.
2. Keys detected as secrets never have their values written into generated env blocks; keep TODO notes escaped and tested.
3. `db_password` stays sensitive with no default; no credentials committed in templates or fixtures (use synthetic sentinel values).
4. Object storage/private DB defaults remain private unless the user explicitly opts into public ingress; public exposure stays visible in generated HCL.
5. Generated HCL changes must pass strict Terraform fmt/init/validate/mock-plan verification and golden parity for both runners.
6. Release/install changes must keep checksum verification, no `sudo`, minimal workflow permissions, and no secret leakage.
7. Do not claim macOS signing, notarization, or Homebrew tap publication unless the corresponding secrets/steps/assets exist; `v0.5.0` is the current Rust release.

## Known limitations

- Secret detection is heuristic key-name matching; misnamed secrets leak into HCL env, and false positives only produce unnecessary TODOs. There is no interactive secret value collection, encrypted spec format, or secret manager provisioning.
- Generated infrastructure lacks TLS/HTTPS listeners, WAF, IAM policy hardening, backups/retention, encryption configuration, VPC flow logs, private endpoints, and Azure private networking (Flexible Server/Container Apps integration is TODO). Stateful workloads, persistent mounts, and image build/push are deferred.
- MCP/NDJSON clients are trusted local callers. Paths and output directories supplied by an agent are written under the current user's permissions; validate paths before calling.
- Terraform CI mocks providers and never touches cloud accounts; runtime security of applied infrastructure is unverified here.
- Supply-chain scanning covers npm and Rust lockfiles; Terraform provider binaries are downloaded by Terraform and only constrained by version ranges, not vendored/locked by DoDeploy.
