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

Interactive TTY cancellation (Ctrl+C/Escape) exits `130`. Non-TTY plain interview fails with `interview.tty_required`; plain `--json` with an interview fails with `interview.json_unsupported` (preserving the TypeScript contract). Use `--no-interview`, `--spec`, or `--protocol ndjson` for automation.

## Stack and status

| Area | State | Notes |
| --- | --- | --- |
| Rust CLI (`rust/`) | Primary implementation | `dodeploy` binary: `analyze`, `generate`, `doctor`, `capabilities`, `mcp`; adds spec/preview, capability manifest, NDJSON interview, MCP, and hardened input/provider handling. 78 shared golden cases pass against TS and Rust; 111 Rust tests. |
| TypeScript CLI (`@archbaer/dodeploy` 0.3.2) | Parity oracle / tests | Retained as the reference implementation and parity oracle; npm package remains 0.3.2. TS and Rust are fixed together where golden parity requires. |
| Rust distribution | Wired; release pending | `release-rust.yml`, `install.sh`, and Homebrew formula template exist; Rust is the primary release target. Older TS npm release workflow remains until Rust assets are published. macOS signing/notarization is not wired; Homebrew tap updates require `HOMEBREW_TAP_TOKEN` (otherwise the formula stays a release asset). |
| Terraform verification | In CI | Strict `terraform fmt`, `init -backend=false`, `validate`, and mocked `terraform test` plan for AWS, GCP, and Azure on Terraform 1.9.8. Mock plans do not deploy. |
| Deferred runtime work | Explicit `TODO(dodeploy)` | Stateful VMs, persistent volume mounts, secret injection, image build/push, some networking/firewall work, managed MongoDB on GCP/Azure, and extra public routes. |

**Stack:** Node.js ≥ 22.12, TypeScript, Commander, Clack, Zod, YAML, tsup, Vitest, Biome. Rust 2024: `clap`, `cliclack`, `serde`, `indexmap`, `yaml_serde`; synchronous stdio MCP server with no async runtime. Generated HCL targets Terraform providers `hashicorp/aws ~> 5.0`, `hashicorp/google ~> 6.0`, or `hashicorp/azurerm ~> 4.0`.

## Quick start

### Rust CLI (primary implementation)

Requires a stable Rust toolchain.

```bash
(cd rust && cargo build --release --locked)
rust/target/release/dodeploy capabilities --json
rust/target/release/dodeploy analyze docker-compose.yaml --provider aws --json
rust/target/release/dodeploy generate docker-compose.yaml --provider aws --budget balanced --no-interview
```

### TypeScript oracle CLI (v0.3.2)

Requires Node.js 22.12 or later. The TS CLI remains the parity oracle while Rust distribution cutover is pending.

```bash
npx @archbaer/dodeploy doctor docker-compose.yaml
npx @archbaer/dodeploy analyze docker-compose.yaml --provider aws
npx @archbaer/dodeploy generate docker-compose.yaml --provider aws --no-interview
cd dodeploy-infra && terraform init && terraform plan
```

`generate` is interactive by default; pass `--no-interview` (and `--provider aws|gcp|azure`) for scripts. Omit the Compose path to start from the interview: `npx @archbaer/dodeploy generate`. The published TypeScript CLI does not expose `capabilities`, `--spec`, `--preview`, `--protocol`, or `mcp`.

### Rust release installer and Homebrew (pending release/cutover)

The release workflow and installer assume a GitHub Release tagged `v<version>` containing `dodeploy-v<version>-<target>.tar.gz`, `SHA256SUMS`, and `dodeploy.rb`. No Rust release is claimed as complete yet; do not rely on these until Rust assets are published and cut over.

```bash
# POSIX installer: macOS arm64/x86_64 and Linux musl x86_64/aarch64.
# Verifies SHA-256, installs to ~/.local/bin by default, never invokes sudo.
curl -fsSL https://raw.githubusercontent.com/Archbaer/DoDeploy/main/install.sh | sh

# Homebrew: only after the formula is published to Archbaer/homebrew-tap
# (the workflow updates the tap when HOMEBREW_TAP_TOKEN is configured; otherwise
# copy dodeploy.rb from the GitHub Release).
brew tap archbaer/tap
brew install dodeploy
```

macOS Developer ID signing/notarization and Linux binary signing are not implemented. Integrity currently relies on checksums, GitHub artifact attestations, and release provenance. See [Install](docs/install.md).

## What it generates

By default `generate` writes six files to `dodeploy-infra/`: `providers.tf`, `variables.tf`, `network.tf`, `compute.tf`, `data.tf`, and `outputs.tf`. AWS additionally emits `ec2.tf` or `apprunner.tf` when those targets are used. Preview mode renders the same map without creating the output directory.

| Workload | AWS | GCP | Azure |
| --- | --- | --- | --- |
| Stateless containers / workers / cron | ECS Fargate + ALB; EC2 single box; App Runner (web + pushed ECR image) | Cloud Run services and jobs | Container Apps |
| Postgres / MySQL | RDS (private) | Cloud SQL (private IP) | Flexible Server (firewall/VNet manual TODO) |
| Redis | ElastiCache | Memorystore | Azure Cache for Redis |
| MongoDB | DocumentDB | Deferred (no native managed service) | Deferred (Cosmos DB) |
| Object storage | S3 + public access block | GCS + uniform access | Storage account + private containers |
| Stateful workloads, persistent volumes | Deferred TODOs | Deferred TODOs | Deferred TODOs |

A recommendation (for example ECR, Secrets Manager, EFS, Cloud CDN, Azure Files) does not imply the renderer emits every resource. See [Providers](docs/providers.md) and [Generated Terraform](docs/generated-terraform.md) for exact mappings and limitations.

## Technical decisions

| Decision | Reason |
| --- | --- |
| Compose → cloud-neutral ProjectIR → provider renderers | Rules and HCL stay testable and provider-specific limits stay explicit |
| Local-only generation | No cloud credentials or API calls; review happens before `terraform apply` |
| JSON envelope `schemaVersion: "1.0"` with stable diagnostic `code`/`stage` | Scripts and agents parse one contract; exit 0 success/deferred, 1 error |
| Frozen TypeScript golden corpus (78 cases) | Rust rewrite is checked byte-for-byte against the TS oracle for stdout, stderr, exit, and generated files |
| Explicit `TODO(dodeploy)` lines and `deferred` array | Unimplemented runtime details stay visible; `generate` reports `status: "deferred"` |
| Spec + preview before write; MCP preview by default | Agent workflows can inspect output without mutating disk |
| Exact npm dependency versions and lockfile-only Rust builds | Reproducible CI and release artifacts |

## Security invariants

- DoDeploy does not call cloud APIs, read cloud credentials, or apply Terraform.
- Generated environment blocks omit keys heuristically detected as secrets (`PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, `CRED`); they emit `TODO(dodeploy)` injection notes instead.
- `db_password` is a required sensitive Terraform variable with no default. AWS RDS is `publicly_accessible = false` and GCP Cloud SQL disables public IPv4; Azure Flexible Server firewall/VNet integration remains a manual TODO.
- Generated object storage uses private-oriented defaults: S3 public access block, GCS uniform bucket-level access, Azure private containers (no public IAM policy is added).
- Release installers verify SHA-256 before extracting and never invoke `sudo`; CI runs OSV, `cargo-deny`, and npm audit gates.
- Gaps: many developer/runtime items are still TODO; stateful, mounts, secrets, some networking, and image builds are not production-ready.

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
