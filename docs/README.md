# DoDeploy documentation

DoDeploy turns Compose files, an interactive interview, or a ProjectIR JSON spec into editable Terraform for AWS, GCP, and Azure. It runs locally and never provisions resources.

Current state: the Rust CLI in `rust/` is the implementation; package version is 0.6.0. The previously published release is 0.5.0, available through GitHub Releases, npm, GitHub Packages, and Homebrew. See [Upgrading to 0.6.0](upgrading-to-0.6.0.md). It passes all 78 frozen golden cases and adds capability/spec/preview, NDJSON interview, and an MCP server. The TypeScript oracle has been retired.

## Start here

| Goal | Document |
| --- | --- |
| Install or build the CLI | [install.md](install.md) |
| Upgrade an existing deployment | [upgrading-to-0.6.0.md](upgrading-to-0.6.0.md) |
| Preserve existing infrastructure across regenerations | [persistent-settings.md](persistent-settings.md) |
| Commands, flags, envelope, exit and error codes | [cli-reference.md](cli-reference.md) |
| Drive DoDeploy from an LLM/agent | [agent-guide.md](agent-guide.md) |
| Interactive TTY and NDJSON interview behavior | [interview.md](interview.md) |
| Provider recommendations, renderer mappings, limitations | [providers.md](providers.md) |
| AWS deployment and migration | [aws.md](aws.md) |
| Azure deployment and migration | [azure-migration.md](azure-migration.md) |
| GCP deployment, production settings, and upgrades | [gcp.md](gcp.md) |
| Files, resources, variables, TODO/deferred behavior | [generated-terraform.md](generated-terraform.md) |
| Pipeline, IR, module layout, parity design | [architecture.md](architecture.md) |
| Test layers, Terraform verification, golden parity | [testing.md](testing.md) |
| Build, run, and debug locally | [local-development.md](local-development.md) |
| Local-only boundary, secret handling, supply chain | [security.md](security.md) |
| GitHub Actions jobs and release workflows | [ci.md](ci.md) |

## Historical design notes

- [Rust rewrite plan](rust-rewrite-plan.md) — phase structure and agent-first design rationale; do not treat its phase status as current unless it matches the repository.
- [CLI/interview/Terraform evaluation plan](ai-cli-evaluation.md) — historical requirements and scenario catalog planning.

## Quick orientation

```mermaid
flowchart LR
  INPUT[Compose / spec / interview] --> IR[ProjectIR]
  IR --> RULES[Provider recommendations]
  IR --> HCL[Terraform fileset]
  RULES --> RESULT[JSON envelope + diagnostics + deferred]
  HCL --> RESULT
  HCL --> DISK[dodeploy-infra/*.tf]
```

- Analysis and generation call no cloud APIs. `terraform init/plan/apply` are separate, user-run steps.
- Agent surfaces: `capabilities`, `generate --spec`, `--preview`, `--protocol ndjson`, `mcp`.
- Generated output is a starter. Review every `TODO(dodeploy)` item and Terraform plan before applying.
- 78 golden cases (`tests/golden/cases.json`) compare Rust stdout, stderr, exit code, and files byte-for-byte against frozen snapshots; Rust has 163 tests. CI verifies Terraform formatting, initialization, validation, and mocked plans for all three providers on Terraform 1.9.8.
