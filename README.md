# DoDeploy

Turn a `docker-compose.yaml` into reviewable Terraform for AWS, GCP, or Azure — locally; when there is no Compose file, use the interview or pass a ProjectIR spec.

[![CI](https://github.com/Archbaer/DoDeploy/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Archbaer/DoDeploy/actions/workflows/ci.yml)
[![npm version](https://img.shields.io/npm/v/@archbaer/dodeploy)](https://www.npmjs.com/package/@archbaer/dodeploy)
[![License](https://img.shields.io/github/license/Archbaer/DoDeploy)](LICENSE)

DoDeploy reads Compose, recommends managed cloud services with rationale and cost tiers, and writes editable Terraform HCL. It runs locally: no cloud API calls, no credentials required to analyze or generate, and no provisioning. Generated files are a starter to review; unfinished work is marked with `TODO(dodeploy)` comments and reported as `deferred`.

## Architecture

```mermaid
flowchart LR
  C[docker-compose.yaml] --> N[Parse · validate · normalize]
  SPEC[ProjectIR spec<br/>--spec file or -] --> IR[Project IR]
  Q[Interview<br/>TTY cliclack or NDJSON] --> IR
  N --> IR
  CAP[capabilities manifest] --> MCP[MCP server / CLI]
  MCP --> IR
  IR --> RULES[Provider rules + recommendations]
  RULES --> RENDER[Render HCL + diagnostics]
  RENDER --> OUT[Write .tf fileset<br/>or preview only]
  RENDER --> DEF[deferred TODO items]
  OUT --> JSON[one-line JSON envelope<br/>schemaVersion 1.0]
  DEF --> JSON
```

## Core flows

### Compose → Terraform

```mermaid
flowchart LR
  Y[Compose YAML] --> P[Parse + validate]
  P --> N[Normalize services, ports, env, secrets, datastores, volumes, dependencies]
  N --> I[ProjectIR + derived network rules]
  I --> R[Provider recommendations]
  R --> H[Render providers.tf variables.tf network.tf compute.tf data.tf outputs.tf]
  H --> W[Write to dodeploy-infra/ or preview without writing]
  W --> T[Terraform fmt / init / plan — review before apply]
```

### Agent one-shot: spec, preview, MCP

```mermaid
flowchart LR
  A[capabilities or MCP tools/list] --> B[analyze --json / read recommendations]
  B --> S[generate --spec spec.json --preview --json]
  S --> V{Review preview, diagnostics, deferred}
  V -->|accept| W[generate --spec spec.json --out dodeploy-infra --json]
  V -->|change| S
  W --> TF[Generate only; user runs terraform plan/apply]
```

The Rust CLI adds `capabilities`, `--spec`, `--preview`, `--protocol ndjson`, and an `mcp` stdio JSON-RPC server. MCP `dodeploy_generate` previews by default and writes only when `out` is supplied (unless `preview: true`). Interview protocols and the MCP surface are documented in [Agent guide](docs/agent-guide.md) and [Interview](docs/interview.md).

### Explanatory interview

```mermaid
flowchart LR
  G[dodeploy generate] --> M{Mode}
  M -->|TTY stdin| H[cliclack prompts<br/>prints why + details]
  M -->|--protocol ndjson| P[question / answer / error / result line events]
  H --> IR[ProjectIR]
  P --> IR
  IR --> R[Rules → render → write]
```

Interactive TTY cancellation (Ctrl+C/Escape) exits `130`. Non-TTY plain interview fails with `interview.tty_required`; plain `--json` with an interview fails with `interview.json_unsupported` (preserving the original contract). Use `--no-interview`, `--spec`, or `--protocol ndjson` for automation.

## Stack and status

| Area | State | Notes |
| --- | --- | --- |
| Rust CLI (`rust/`) | Primary implementation | `dodeploy` binary: `analyze`, `generate`, `doctor`, `capabilities`, `mcp`; adds spec/preview, capability manifest, NDJSON interview, MCP, and hardened input/provider handling. 78 frozen golden cases and 272 Rust tests pass. |
| Rust distribution (0.6.0) | Current published release | [v0.6.0](https://github.com/Archbaer/DoDeploy/releases/tag/v0.6.0) is available through GitHub Releases, npm (`@archbaer/dodeploy`), GitHub Packages, Homebrew, and `install.sh`. `release-rust.yml` builds and publishes all four macOS/Linux binaries. macOS Developer ID signing/notarization and Linux binary signing remain pending. |
| Terraform verification | In CI | Strict `terraform fmt`, `init -backend=false`, `validate`, and mocked `terraform test` plan for AWS, GCP, and Azure on Terraform 1.9.8. Mock plans do not deploy. |
| Deferred runtime work | Explicit `TODO(dodeploy)` | Stateful VMs, persistent volume mounts, managed MongoDB on GCP/Azure, extra public routes, and automated image build/push. AWS/GCP/Azure render provider secret injection and container registries; application auth/WAF and ACM certificate selection remain manual. |

**Stack:** Release binary: Rust 2024 (`clap`, `cliclack`, `serde`, `indexmap`, `yaml_serde`, `tempfile`), synchronous stdio MCP server with no async runtime. Node.js ≥ 22.12 runs the npm wrapper, repository scripts, Biome, and the Vitest Terraform suite. Generated HCL targets Terraform providers `hashicorp/aws ~> 5.0`, `hashicorp/google ~> 6.0`, or `hashicorp/azurerm ~> 4.0`.

## What it generates

By default `generate` writes six Terraform files to `dodeploy-infra/`: `providers.tf`, `variables.tf`, `network.tf`, `compute.tf`, `data.tf`, and `outputs.tf`, plus `.dodeploy-manifest.json` to track generated content. For safe regeneration and persistent settings, see [Generated Terraform](docs/generated-terraform.md#write-preview-and-error-behavior) and [Persistent upgrade settings](docs/persistent-settings.md). AWS additionally emits `ec2.tf` or `apprunner.tf` when those targets are used. Preview mode renders the same map without creating the output directory.

| Workload | AWS | GCP | Azure |
| --- | --- | --- | --- |
| Stateless containers / workers / cron | ECS Fargate + ALB; EC2 single box; App Runner (web + pushed ECR image) | Cloud Run services and jobs | Container Apps |
| Postgres / MySQL | RDS (private, reconciled user/db) | Cloud SQL (private IP) | Flexible Server (private VNet/DNS + database) |
| Redis | ElastiCache replication group (TLS + AUTH) | Memorystore | Azure Cache for Redis (TLS) |
| MongoDB | DocumentDB | Deferred (no native managed service) | Deferred (Cosmos DB) |
| Object storage | S3 + public access block | GCS + uniform access | Storage account + private containers |
| Stateful workloads, persistent volumes | Deferred TODOs | Deferred TODOs | Deferred TODOs |

A recommendation does not imply every provider emits the resource: AWS/Azure render secrets and ECR/ACR pull paths, while EFS, Cloud CDN, and Azure Files remain recommendation/deferred work. See [Providers](docs/providers.md) and [Generated Terraform](docs/generated-terraform.md) for exact mappings and limitations.

## Technical decisions

| Decision | Reason |
| --- | --- |
| Compose → cloud-neutral ProjectIR → provider renderers | Rules and HCL stay testable and provider-specific limits stay explicit |
| Local-only generation | No cloud credentials or API calls; review happens before `terraform apply` |
| JSON envelope `schemaVersion: "1.0"` with stable diagnostic `code`/`stage` | Scripts and agents parse one contract; exit 0 success/deferred, 1 error |
| Frozen golden corpus (78 cases) | Rust CLI output is checked byte-for-byte against reviewed snapshots for stdout, stderr, exit, and generated files |
| Explicit `TODO(dodeploy)` lines and `deferred` array | Unimplemented runtime details stay visible; `generate` reports `status: "deferred"` |
| Spec + preview before write; MCP preview by default | Agent workflows can inspect output without mutating disk |
| Exact npm dependency versions and lockfile-only Rust builds | Reproducible CI and release artifacts |

## Security invariants

- DoDeploy does not call cloud APIs, read cloud credentials, or apply Terraform.
- Generated environment blocks keep secret keys (`PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, `CRED`) out of plain environment values. AWS uses Secrets Manager + ECS secrets/IAM; Azure uses Container Apps secrets; on AWS Fargate and Azure, legacy `_FILE` entries are translated to their base env/DSN variable with a deferred item (verify the app supports it). EC2 and GCP mount supported secret files; see [Compose secrets](docs/security.md#compose-secrets-and-environment-files).
- Database and Redis password variables are required sensitive Terraform inputs with no defaults; mappings stay stable across regeneration. AWS RDS is private with reconciled username/database, ElastiCache uses TLS/AUTH, and Azure Flexible Server uses a delegated subnet/private DNS and VNet-integrated Container Apps environment with public network access disabled.
- Generated object storage uses private-oriented defaults: S3 public access block, GCS uniform bucket-level access, Azure private containers (no public IAM policy is added).
- Release installers verify SHA-256 before extracting and never invoke `sudo`; CI runs OSV, `cargo-deny`, and npm audit gates.
- Gaps: stateful VMs, persistent mounts, automated image build/push, and application-level auth/WAF remain manual or deferred; review generated IAM, network, and production controls before applying.

## Docs

- [Docs index](docs/README.md)
- [Install](docs/install.md)
- [CLI reference](docs/cli-reference.md)
- [Agent guide (spec, preview, NDJSON, MCP)](docs/agent-guide.md)
- [Interview and protocols](docs/interview.md)
- [Providers and rule mappings](docs/providers.md)
- [Generated Terraform](docs/generated-terraform.md)
- [Architecture](docs/architecture.md)
- [Testing and golden parity](docs/testing.md)
- [Local development](docs/local-development.md)
- [Security model](docs/security.md)
- [CI and releases](docs/ci.md)
- [Rust rewrite plan](docs/rust-rewrite-plan.md)
- [CLI/interview/Terraform evaluation plan](docs/ai-cli-evaluation.md)

## License

Apache-2.0
