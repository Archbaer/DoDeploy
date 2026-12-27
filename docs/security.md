# Security model

DoDeploy is a local generator and analyzer. Its security-relevant properties are: no cloud mutations, explicit handling of secrets, conservative generated defaults, reproducible supply chain, and verified release artifacts. Many generated resources are incomplete starters; review is mandatory.

## Scope and trust boundaries

- Analysis, interviews, rendering, golden tests, and mocked Terraform plans run locally. The runtime code contains no cloud API clients or HTTP calls.
- DoDeploy does not validate or store cloud credentials, does not call cloud APIs, and does not run `terraform init/plan/apply` itself. `doctor` invokes local `terraform version` only to report availability.
- The MCP server (`dodeploy mcp`) reads stdin lines and invokes the same local capability/analyze/generate/doctor code. It runs with the invoking user's filesystem permissions. Treat it as a local tool: do not expose stdio to untrusted clients, and constrain output paths supplied as `out`.
- The POSIX installer and release workflows contact GitHub. Terraform CLI/provider downloads and state management are outside DoDeploy.

## Secret handling

Compose/interview/spec secrets are represented as **key names** in `ComputeUnit.secrets` plus normal env values in the IR. The key heuristic marks env keys containing `PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, `CRED`, `DSN`, `PWD`, or `CONNECTION_STRING` (case-insensitive), keys named `URI` or ending in `_URI`, URLs containing passwords, and Docker secret file contracts `*_FILE=/run/secrets/*`.

The same detection applies to Compose, JSON specs, interviews, and MCP. It also detects credentials in IPv6 and malformed URLs, JDBC and libpq connection strings, and JSON or YAML configuration stored in environment variables. Commands, entrypoints, and health checks containing literal credentials are rejected before rendering; the error names only the service and field. Commands may still read credentials at runtime from environment variables or files.

- Renderers omit env entries whose key is in `secrets` from all plain generated environment blocks (Fargate task definitions, EC2 docker commands, App Runner runtime env, Cloud Run env, Container Apps env).
- AWS renders Secrets Manager secret/version resources, ECS task `secrets`, and a scoped execution-role `secretsmanager:GetSecretValue` policy; Azure renders Container Apps top-level `secret` blocks, sensitive Terraform variables, and env `secret_name` references. On AWS Fargate and Azure, `*_FILE=/run/secrets/*` entries are translated to the base environment variable, and each translation produces a deferred item. Applications that only read files need manual mounting or entrypoint adaptation. AWS rejects conflicting file and direct definitions; Azure reports the conflict as a deferred item. App Runner injects Secrets Manager references, and EC2 retrieves secrets at startup and mounts valid file secrets at their original paths. GCP injects or mounts Secret Manager secrets using a dedicated service account per service; see [GCP deployments](gcp.md).
- Secret **values** are not intentionally emitted as literals into HCL: values come from sensitive variables or computed resource attributes (e.g. Redis access key/RDS endpoint). Rust provider tests under `rust/src/providers/*/tests.rs` check sentinel secret values are absent and that service/secret names cannot break out of comments (escaped with JSON/HCL quoting). Names in comments are escaped; labels are sanitized to Terraform labels.
- Non-secret env values are inlined into generated HCL, and preview/JSON results contain rendered files. Do not put secret values in env/specs that you share, log, or send to an LLM; use `secrets` keys and provide values outside DoDeploy.
- Generated `variable "db_password"` and, when applicable, `variable "redis_password"` are `sensitive = true` with no defaults (Redis AUTH token validation enforces 16–128 allowed chars). Managed databases/Redis use those variables; set them via `TF_VAR_*` or a secrets backend, never hard-code them.
- AWS validates database passwords and requires a distinct password for each datastore. Generated Fargate PostgreSQL and MySQL connection strings use a restricted application user that the operator must create; see [aws.md](aws.md).
- Azure validates database passwords and requires distinct passwords for separate databases. Azure production applications use a restricted database user that the operator must create; see [Azure deployment and migration](azure-migration.md).
- GCP validates database passwords. In production, non-root Cloud SQL application users receive separate password variables. Cloud SQL built-in users still have broad privileges by default; restrict them after creation. See [GCP deployments](gcp.md).
- All providers resolve database connections from the original URL or an unambiguous service configuration. External, ambiguous, or incompatible connections require a separate sensitive Terraform variable.
- Terraform state will contain sensitive values (including generated passwords) after apply; do not commit state files. With `--budget production`, AWS generates a partial S3 backend with `encrypt = true`, Azure generates a partial Azure backend using Microsoft Entra ID authentication, and GCP generates a partial Cloud Storage backend. Supply the backend settings with `-backend-config`, restrict access, and enable AWS state locking. Azure and GCP backends provide their own state locking. Other budgets use local state unless you configure a backend yourself. See [Supported backend settings](persistent-settings.md#supported-backend-settings) and the provider-specific remote-state guidance.
- The output manifest `.dodeploy-manifest.json` records checksums of generated files. DoDeploy refuses to overwrite modified generated files unless `--force` is supplied.

### Compose secrets and environment files

DoDeploy records a service's Compose `secrets` in `compute[].secretMounts`, including custom targets. If the service already references the same path through a `*_FILE` variable, the existing file-secret translation is preserved. Otherwise:

- GCP Cloud Run mounts the secret as a file. When several secrets share a directory, Cloud Run mounts them in separate directories and reports the changed paths as deferred items.
- Azure Container Apps mounts a secret volume when the target filename is a valid Azure secret name (lowercase letters, digits, and hyphens). That volume contains all secrets of the same container app. Other filenames are delivered as secret environment variables with a deferred item.
- AWS Fargate injects the secret as an environment variable and reports a deferred item explaining how to adapt the application.
- AWS EC2, App Runner, and stateful workloads report manual delivery requirements.

DoDeploy does not read the contents of Compose secret files; supply their values through the generated sensitive Terraform variables. A service secret mount that refers to an undeclared secret is an error. A legacy `*_FILE=/run/secrets/...` reference to an undeclared secret remains supported and produces a deferred item.

`env_file` accepts a path or a list of paths and `{path, required, format}` objects. Relative paths are resolved beside the Compose file. Later files override earlier files, and the service's `environment` overrides all files. Loaded values receive the same secret detection as inline environment variables. Values are interpolated unless they are single-quoted or the file uses `format: raw`; see [Interpolation](architecture.md#interpolation). Missing optional files are skipped; other unreadable files produce deferred items. Malformed files cause an error that reports the line number without the contents.

## Generated Terraform defaults

These are starter defaults, not a guarantee of production security:

| Area | Implemented default | Caveat |
| --- | --- | --- |
| AWS RDS/DocumentDB/ElastiCache subnet groups | Private subnets; RDS and DocumentDB encrypted storage with backup retention/final snapshot; RDS `publicly_accessible = false`; ElastiCache TLS + at-rest encryption + AUTH token; production adds RDS Multi-AZ/deletion protection and Redis HA/alarms/logs/S3 backend | Security group rules derive from dependency/URL graph; custom KMS/replica/instance sizing needs review; Redis AUTH token supplied by variable. |
| AWS S3 | Bucket + all four S3 public access blocks true | No encryption/versioning/lifecycle/bucket policy or CloudFront; bucket name combines the project-derived name with a random suffix from `random_id`; preserve that resource in Terraform state to keep the bucket name stable. |
| AWS ALB/EC2 | ALB target health checks follow Compose healthchecks; egress scoped to VPC + 443; HTTP unless `certificate_arn` is set (then HTTPS 443 + HTTP 80 redirect) | Production requires `certificate_arn`; configure app auth/WAF; EC2 box is a public-IP `t3.small` with Docker and no HA/hardening; with multiple public routes + `certificate_arn`, HTTPS stays on each unique Compose host port because no host/path routing is generated. |
| GCP Cloud SQL | `ipv4_enabled = false`, private network/peering, daily backups; production adds regional HA, TLS, separate application passwords and deletion protection | Cloud SQL built-in users receive broad database privileges by default; restrict them as needed. |
| GCP Memorystore Redis | Private network; production adds Standard HA, AUTH, TLS, persistence, and deletion protection | Production clients must trust the mounted Redis CA certificate; non-production Redis does not enable AUTH or TLS. |
| GCP Cloud Run / GCS | HTTPS and IAM authentication; internal-only ingress for services without public TCP ports; dedicated service accounts and Secret Manager; private GCS buckets | Grant intended public callers access explicitly; no Cloud CDN; extra public ports warn/TODO. |
| Azure storage/Redis | Blob containers private; Redis non-SSL disabled, TLS 1.2, TLS DSN/access-key secret; production Standard HA with private endpoint and public access disabled; Container Apps workload-profiles environment on a delegated /23 subnet | Storage account LRS only, no private endpoint; non-production Redis remains publicly reachable; verify new deployments in Azure. |
| Azure Flexible Server | Reconciled admin login/database resource, delegated subnet, private DNS zone/link, public access disabled, distinct validated passwords per database; production adds HA/backups/prevent-destroy and separate application users | Production application users require manual creation; non-production applications use administrator credentials; private SKU/region availability and MySQL/Postgres role/extension setup need review; no Key Vault wiring. |
| Stateful/volumes | Not emitted; warnings + TODO | Never assume a recommendation means the resource or security control exists. |

No provider lock/hashes are generated; Terraform initializes against the provider constraints (`~>` minor ranges) and your registry. Review generated resource details and run `terraform plan` before applying.

## Supply-chain controls

| Control | Where / behavior |
| --- | --- |
| Locked npm install | `npm ci` from `package-lock.json`; CI matrix Node 22.12.0 and 24. |
| Exact dependency versions | `scripts/check-exact-versions.mjs` rejects non-`x.y.z` specs; `scripts/check-engines.mjs` verifies declared Node engine satisfies production dependency engines. |
| npm vulnerability audit | Quality job runs `npx audit-ci --high`. |
| Locked Rust builds | CI uses `cargo test --locked`, `cargo clippy --all-targets --locked`, `cargo build --release --locked`; `rust/Cargo.lock` is committed. |
| Cargo deny | `rust/deny.toml`: deny yanked advisories, deny unknown registries/git sources, allow-list licenses, warn multiple crate versions; CI runs `cargo deny check advisories bans sources licenses`. |
| OSV scan | CI `scan` job runs OSV scanner action v2.7.1 on `package-lock.json`, `rust/Cargo.lock`, and recursive `./`. |
| Dependency updates | No automated dependency bot (Dependabot removed); updates are manual, pinned, and reviewed together with lockfile diffs. |
| Database hint redaction | Missing-database recommendations detect connection URL schemes and redact userinfo/query/fragment before emitting rationale (`scheme://***@host/path`). |
| MCP spec temp file | MCP temp specs use `tempfile` (`0600` on Unix) with RAII cleanup and UTF-8 path validation; temp files are removed on normal/error/drop paths. |
| CI quality gates | Exact dependency/version and Node-engine guards, Biome format/lint, npm audit, Rust fmt/clippy/tests/release build/golden parity, Rust line coverage >=80%, and strict Terraform fmt/init/validate/mock plan. |
| Read-only default permissions | `ci.yml` sets `permissions: read-all`. `release-rust.yml` grants build jobs minimal permissions plus provenance attestation permissions; only the publish job gets `contents: write`. |

## Release and installer integrity

### Rust release (primary distribution)

`.github/workflows/release-rust.yml` is the only release workflow; the former TypeScript npm release workflow was removed at cutover.

- Tag must equal `v<version>` from `rust/Cargo.toml` and `package.json` must match; workflow refuses mismatches and refuses an existing tag pointing at a different commit.
- Build jobs run with `contents: read`, `id-token: write`, `attestations: write`, build locked release for four targets (macOS native; Linux musl via `cross`), verify `dodeploy --version` on smoke-enabled targets, package single-binary tarballs, and attach build provenance via `actions/attest-build-provenance`.
- Publish job (`contents: write`, `packages: write`, `id-token: write`) generates `SHA256SUMS`, renders the Homebrew formula (`packaging/render-homebrew-formula.mjs`), creates/updates the GitHub Release, uploads assets idempotently with `gh release upload --clobber`, stages the four built binaries under `vendor/<target>/dodeploy`, and publishes the npm wrapper `@archbaer/dodeploy@<version>` to npmjs (`--provenance --access public`) attempting npm Trusted Publishing/OIDC first, with a package-scoped `NPM_TOKEN` fallback while npm rejects immutable OIDC subjects (`npm/cli#9969`), and to GitHub Packages with the workflow token. The wrapper has no runtime npm dependencies.
- Homebrew tap update uses optional secret `HOMEBREW_TAP_TOKEN` with contents write access to `Archbaer/homebrew-tap`; `v0.6.0` `Formula/dodeploy.rb` is published to the tap. Without the secret it skips the tap update; the formula stays a release asset and can be copied into the tap manually. No secret values are printed.

Installer (`install.sh`): downloads over HTTPS from GitHub Releases or a supplied base URL, requires a valid 64-hex SHA-256 entry in `SHA256SUMS` for the exact asset, verifies with `sha256sum`, `shasum -a 256`, or `openssl dgst -sha256`, extracts only `dodeploy`, checks target directory is writable, copies to a temp file then `mv -f` into place, and never invokes `sudo`. It optionally appends a PATH line to `.zshrc`/profile unless `--no-modify-path`. Missing/empty checksums, unsupported OS/arch, non-writable directories, and checksum mismatch fail non-zero.

Caveats:

- Checksums and tarballs come from the same release origin (GitHub); use GitHub artifact attestations/provenance verification for stronger supply-chain assurance. TLS/GitHub account security is part of the trust boundary.
- **macOS Developer ID signing and notarization are not wired.** Linux binaries are unsigned. Expect Gatekeeper friction on macOS until conditional signing steps and secrets are added.
- Rust 0.6.0 release assets, npm 0.6.0, GitHub Packages 0.6.0, and the 0.6.0 Homebrew tap formula are published (`v0.6.0` GitHub Release assets are live). npm 0.6.0 is `latest` and includes all four platform binaries. Homebrew formula installation on Homebrew 7+ requires `brew trust archbaer/tap`. Do not claim Apple signing/notarization.

## Invariants to preserve when changing code

1. No cloud API calls, credential reads, or automatic provisioning in runtime code.
2. Keys detected as secrets never have their values written as plain env literals; provider secret blocks/references stay scoped, TODO notes escaped, and `_FILE` handling tested.
3. `db_password`/`redis_password` stay sensitive with no defaults; no credentials committed in templates or fixtures (use synthetic sentinel values).
4. Object storage/private DB defaults remain private unless the user explicitly opts into public ingress; public exposure stays visible in generated HCL.
5. Generated HCL changes must pass strict Terraform fmt/init/validate/mock-plan verification and golden parity for both runners.
6. Release/install changes must keep checksum verification, no `sudo`, minimal workflow permissions, and no secret leakage.
7. Do not claim macOS signing, notarization, or Homebrew tap publication unless the corresponding secrets/steps/assets exist; `v0.6.0` is the current published Rust release on GitHub, npm, GitHub Packages, and Homebrew.

## Known limitations

- Secret detection is heuristic key-name/`_FILE` matching; misnamed secrets leak into HCL env, and `_FILE` translation on AWS Fargate, App Runner, and Azure assumes the app supports the base env variable. EC2 mounts valid secret files at their original paths. GCP mounts valid secret files; when a file must be relocated because several files share a directory, the application must read the updated path from its `_FILE` variable. There is no interactive secret value collection, encrypted spec format, or Key Vault secret provisioning.
- Generated infrastructure still lacks application auth/WAF, image build/push automation, private endpoints for Azure Storage and non-production Azure Redis, KMS/customer-managed keys, VPC flow logs outside GCP production, and full IAM hardening. AWS ALB HTTPS requires `certificate_arn`; production controls (RDS/Redis HA, backups, logs/alarms, partial remote backend) are emitted under `Budget::production`. Stateful workloads and persistent mounts remain deferred.
- MCP/NDJSON clients are trusted local callers. Paths and output directories supplied by an agent are written under the current user's permissions; validate paths before calling.
- Terraform CI mocks providers and never touches cloud accounts; runtime security of applied infrastructure is unverified here.
- Supply-chain scanning covers npm and Rust lockfiles; Terraform provider binaries are downloaded by Terraform and only constrained by version ranges, not vendored/locked by DoDeploy.
