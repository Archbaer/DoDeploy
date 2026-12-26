# CLI reference

The Rust CLI (`rust/`) implements package version `0.6.0` and JSON `schemaVersion: "1.0"`:

- `analyze`, `generate`, `doctor`, `capabilities`, `mcp`; `generate` flags include `--interview`, `--spec`, `--preview`, `--protocol <name>`, `--force`, `--fail-on-deferred`, and `--strict-production`.

Non-interview behavior matches the frozen golden corpus (78 cases). See [Agent guide](agent-guide.md) for spec/preview/MCP workflows and [Interview](interview.md) for TTY/NDJSON details.

## Command surface

```text
Usage: dodeploy [COMMAND]

Commands:
  analyze       Parse a compose file and report findings + recommendations
  generate      Compose (or interview) → rules → Terraform fileset on disk
  capabilities  Machine-readable provider, option, and command catalog
  doctor        Check your environment (terraform, runtime, compose file)
  mcp           Run a synchronous MCP server over stdio (newline-delimited JSON-RPC 2.0)
```

No subcommand prints help. `--help` exits 0. `--version` prints `dodeploy 0.6.0`.

Parse/usage errors exit `1` (not `2`). With `--json` on `analyze`/`generate`/`doctor` (or `capabilities`), malformed usage is returned as a one-line JSON envelope with diagnostic `cli.usage_error`, stage `cli`; without `--json` it prints to stderr. With `--protocol ndjson`, usage errors are emitted as a protocol `result` event.

## `analyze`

```text
dodeploy analyze [PATH] [--provider aws|gcp|azure] [--json]
```

| Argument/flag | Default | Notes |
| --- | --- | --- |
| `PATH` | required | Compose YAML file. Missing path is `input.required`; unreadable file is `input.unreadable`. |
| `--provider <id>` | `aws` | `aws`, `gcp`, or `azure`; unknown is `provider.unknown` before parsing. |
| `--json` | off | One-line JSON `CommandResult` on stdout. |

Reads and validates Compose, normalizes into ProjectIR, and returns provider recommendations with rationale and cost tiers. Writes no files. Exit 0 on success, 1 on error.

```bash
dodeploy analyze docker-compose.yaml --provider aws
dodeploy analyze docker-compose.yaml --provider aws --json
```

Human output prints `=== dodeploy analyze: PATH (provider: aws) ===`, findings, then each recommendation with `[costTier] message` and rationale. JSON includes `diagnostics` and `recommendations` (see envelope below).

## `generate`

```text
dodeploy generate [PATH] [OPTIONS]
```

| Argument/flag | Availability | Default | Notes |
| --- | --- | --- | --- |
| `[PATH]` | Rust | — | Compose file. Omit to start greenfield interview. Mutually exclusive with `--spec` (Rust). |
| `--provider <id>` | Rust | interview asks; non-interview requires | `aws`, `gcp`, or `azure`. Skipped as an interview question when supplied. Overrides IR/spec provider. Non-interactive Compose requires an explicit value; `--spec` may use the spec's default. |
| `--budget <level>` | Rust | `balanced` | `cheapest`, `balanced`, or `production`. Skipped as a question when supplied; overrides spec budget. |
| `-o, --out <dir>` | Rust | `dodeploy-infra` | Output directory. Ignored for writes when previewing; preview does not create it. |
| `--name <name>` | Rust | `app` for interview-only | Project name when no Compose path is supplied. Compose's `name` (or `app`) is used when a path is given. A spec uses `meta.name`. |
| `--no-interview` | Rust | off | Skip interview; requires Compose + `--provider` (unless `--spec`). |
| `--interview` | Rust | default behavior | Explicitly request interview; conflicts with `--no-interview`. |
| `--spec <file\|->` | Rust | — | Read ProjectIR JSON from a file or stdin (`-`). Implies non-interactive; conflicts with `PATH`; `--json` is allowed because no interview runs. |
| `--preview` | Rust | off | Render and return files in the result; do not create/write output directory. Report destination conflicts, regeneration changes, and diffs against existing files. |
| `--protocol <name>` | Rust | — | `ndjson` is implemented. Any other value returns `protocol.unsupported` (stage `input`). `--protocol ndjson` implies interview when no `--spec`; `--json` may accompany it and emits only protocol events. |
| `--fail-on-deferred` | Rust | off | Exit `1` when generated files or preview contain `TODO(dodeploy)`, or diagnostics report manual requirements; result `status` still reports `deferred`. |
| `--strict-production` | Rust | off | Include all warnings and shared production requirements in `deferred`, and exit `1` if any remain. Files are still written for review. |
| `--allow-provider-change` | Rust | off | Approve replacing an existing deployment directory with output for a different provider. Use separate Terraform state. |
| `--region <region>` | Rust | provider default or spec region | Set the destination region. Overrides the region in persistent settings. |
| `--previous-out <dir>` | Rust | none | Preserve password mappings and persistent settings from an existing deployment when generating into a new directory. |
| `--settings <file>` | Rust | `<out>/.dodeploy-settings.json` if present | Load [persistent upgrade settings](persistent-settings.md) and save a copy in the output directory. |
| `--force` | Rust | off | Overwrite or remove conflicting generated output files, including modified and untracked regular files. Symbolic links remain protected. Cannot be combined with `--preview`. |
| `--json` | Rust | off | One-line JSON envelope. Plain `--json` with interview (without `--protocol ndjson`) returns `interview.json_unsupported`. |

### Interview and non-interactive selection

- `generate` without `--no-interview` and without `--spec` runs the interview, even if a Compose path is supplied (the questions then adapt around detected services/datastores/volumes). Use `--no-interview` for deterministic CI/agent generation.
- No Compose path and no interview driver (`--no-interview`) fails with `no compose file given — drop --no-interview to answer a few questions instead` (stage `compose`).
- Non-TTY stdin in plain interview fails fast with `interview.tty_required`; use `--no-interview` or `--protocol ndjson`.
- TTY Ctrl+C/Escape cancels with exit code `130` and `Interview cancelled` (maps `Cancelled` to 130).
- Rust `--protocol ndjson` does not require a TTY and streams line-delimited question/error/result events; see [interview.md](interview.md).

### Output behavior

- Default write: creates `--out`, writes all rendered files, and records checksums in `.dodeploy-manifest.json`. Regeneration removes obsolete files tracked by that manifest and protects modified or untracked files. See [Generated Terraform](generated-terraform.md#write-preview-and-error-behavior). If render produces any `error` diagnostic (for example duplicate labels after Terraform name sanitization), nothing is written and exit is 1.
- `--preview`: returns `preview` map of filename → content and `files` list of filenames; `status` is `success` or `deferred`; does not create the directory. JSON `preview` is omitted on writes.
- `status` is `deferred` when any generated file contains `TODO(dodeploy)` or a diagnostic reports a manual requirement; exit remains 0 unless `--fail-on-deferred` or `--strict-production` is set, in which case exit is 1. Otherwise `status` is `success`.
- Non-JSON output prints written/preview files, recommendations count, diagnostics, deferred items, and `Next: cd <out> && terraform init && terraform plan`.
- Spec input requires `meta.name` in JSON; `--name` does not fill it. Defaults in spec: meta `region: us-east-1`, `source: compose`, `provider: aws`, `budget: balanced`; compute/datastores/storage empty; omitted network uses default VPC/CIDR values.

## `doctor`

```text
dodeploy doctor [PATH] [--json]
```

Checks:

| Check id | Critical? | Behavior |
| --- | --- | --- |
| `terraform` | no | Runs `terraform version`; missing Terraform is advisory and does not fail exit. |
| `runtime` | no | Reports CLI version and platform. |
| `compose` | yes | If `PATH` is given, reads and normalizes it. Missing/unreadable/invalid Compose fails exit 1. Success detail includes service/ datastore count. |

JSON envelope sets `checks` to the array and `status: "error"` when a critical check fails; exit 1 only for critical failures. Without `PATH`, only Terraform and runtime checks run.

```bash
dodeploy doctor docker-compose.yaml --json
```

## `capabilities`

```text
dodeploy capabilities [--json]
```

Prints the capability manifest as one-line JSON; `--json` is accepted and makes no difference because the manifest is always JSON. No files or network I/O.

```json
{"schemaVersion":"1.0","command":"capabilities","version":"0.6.0","providers":[{"id":"aws","targets":["fargate","apprunner","ec2"]},{"id":"gcp","targets":[]},{"id":"azure","targets":[]}],"budgets":["cheapest","balanced","production"],"commands":["analyze","generate","doctor","capabilities","mcp"]}
```

Note: `targets` lists explicit runtime-target choices currently modeled per provider; GCP and Azure currently report empty arrays because their renderers do not expose AWS-style target selection.

## `mcp`

```text
dodeploy mcp
```

Synchronous newline-delimited JSON-RPC 2.0 server over stdio. Supports `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`, `resources/list`, and `resources/read`. Tools: `dodeploy_capabilities`, `dodeploy_analyze`, `dodeploy_generate`, `dodeploy_doctor`. Resource: `dodeploy://capabilities`. Unknown tool arguments are rejected before execution. Full schemas and examples are in [agent-guide.md](agent-guide.md).

## JSON envelope (`CommandResult`)

Every `--json` command result (and the protocol `result` event) is a single JSON line with schema version `1.0`:

```json
{
  "schemaVersion": "1.0",
  "command": "generate",
  "status": "success",
  "provider": "aws",
  "diagnostics": [],
  "recommendations": [],
  "files": ["providers.tf", "variables.tf", "network.tf", "compute.tf", "data.tf", "outputs.tf"],
  "deferred": []
}
```

| Field | Type | Notes |
| --- | --- | --- |
| `schemaVersion` | string | Always `"1.0"` in this release. |
| `command` | string | `analyze`, `generate`, `doctor`, `capabilities`, or `mcp`. |
| `status` | `success` \| `deferred` \| `error` | `deferred` means success with one or more deferred TODO lines; errors exit 1. |
| `provider` | optional string | Omitted when unknown/not determined (for example early unknown provider or doctor). |
| `diagnostics` | array | Each `{code, stage, severity, message, location?}`; severity `info` \| `warning` \| `error`. |
| `recommendations` | array | Each `{ruleId, severity, message, rationale, costTier?, accepted?}`; recommendation severity `info` \| `suggestion` \| `warning`; cost tier `free` \| `low` \| `medium` \| `high`. Current rules omit `accepted`. |
| `files` | string[] | Written filenames, or preview filenames when previewing; empty for analyze/doctor/errors. Ordered by provider renderer. |
| `preview` | optional object | Map of filename → rendered content for preview. Omitted when written. |
| `deferred` | string[] | Trimmed lines containing `TODO(dodeploy)` from rendered files, plus explicit manual-requirement diagnostics. With `--strict-production`, also includes warnings and shared production requirements. |
| `checks` | optional array | Doctor only; each `{id, label, ok, critical, detail}`. |

Diagnostic `code` values:

| Code | Typical stage | Meaning |
| --- | --- | --- |
| `provider.unknown` | `input` | Provider not one of `aws`, `gcp`, `azure`. |
| `budget.unknown` | `input` | Budget not one of `cheapest`, `balanced`, `production`. |
| `input.required` | `input` | Missing required input (for example analyze Compose path, non-interactive provider, MCP `path`/`spec`). |
| `input.invalid` | `input`/`spec`/`compose`/`parse`/`normalize` | Invalid arguments, unreadable spec JSON, invalid Compose/IR content. |
| `input.unreadable` | `compose` | Compose file cannot be read (analyze). |
| `output.write_failed` | `write` | Output directory/file write failure. |
| `render.failed` | `render` | Render-stage warning/error; also used for mapped non-rule diagnostics from render stage (including warnings/info). |
| `rules.failed` | `rules` | Mapped rules-stage diagnostic. |
| `interview.failed` | `interview` | Generic interview failure; also wraps NDJSON EOF/cancel final result. |
| `interview.json_unsupported` | `interview` | Plain `--json` cannot be combined with interview; add `--no-interview` or `--protocol ndjson`. |
| `interview.tty_required` | `interview` | Plain interactive interview run without a TTY stdin. |
| `interview.invalid_answer` | protocol error event | NDJSON answer malformed/wrong id/missing value/invalid option or port; server re-emits question. |
| `interview.eof` | protocol error event | NDJSON stdin closed while waiting for an answer. |
| `interview.cancelled` | protocol error event | Client sent `{"type":"cancel"}`. |
| `protocol.unsupported` | `input` | `--protocol <name>` other than `ndjson`. |
| `cli.usage_error` | `cli` | CLI argument/usage parse error emitted in JSON/protocol mode. |
| `rule.<ruleId>` | varies | Diagnostic tied to a rule id, mapped as `rule.` prefix. |

Features mapped from an IR diagnostic use stage-to-code mapping (`compose`/`spec`/`parse`/`normalize` → `input.invalid`, `render` → `render.failed`, `write` → `output.write_failed`, `interview` → `interview.failed`, `rules` → `rules.failed`).

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Success or deferred generation; analyze success; doctor with no critical failure (including missing Terraform). |
| `1` | Any command error, invalid Compose/IR/spec, unknown provider/budget, JSON-interview rejection, non-TTY interview, protocol error, doctor critical failure, or malformed CLI usage. Rust uses `1` for usage errors (not `2`). |
| `130` | Interactive TTY interview cancelled by Ctrl+C/Escape. NDJSON client cancel instead emits `interview.cancelled` plus an error `result` event and exits `1`. |

`--protocol ndjson` final result is `{"type":"result", ...envelope fields}`; `status: "success"`/`"deferred"` exits 0, `status: "error"` exits 1. See [interview.md](interview.md) for event sequences.
