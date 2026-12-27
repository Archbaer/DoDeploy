# Agent guide

DoDeploy's agent surface is in the Rust CLI (`rust/`). It is deterministic, local-only, and needs no TTY for automation. Build it from source (`cd rust && cargo build --release --locked`) and run `rust/target/release/dodeploy`.

Surfaces:

| Surface | Use |
| --- | --- |
| `capabilities --json` | Discover version, providers, targets, budgets, commands. |
| `analyze ... --json` | Validate Compose and inspect recommendations before generation. |
| `generate --spec ... --preview --json` | One-shot declarative generation with no prompts and no disk writes. |
| `generate --protocol ndjson` | Streaming line-delimited interview for cases needing clarification. |
| `mcp` | Sync stdio JSON-RPC 2.0 server wrapping the same capabilities/analyze/generate/doctor logic. |

Canonical one-shot flow:

```mermaid
flowchart LR
  C[capabilities / MCP tools/list] --> A[analyze or read Compose]
  A --> S[Write ProjectIR spec JSON]
  S --> P[generate --spec --preview --json]
  P --> R[Review diagnostics, recommendations, deferred, preview files]
  R -->|accept| W[generate --spec --out DIR --json]
  R -->|revise| S
  W --> T[User runs terraform fmt/init/plan/apply]
```

Do not auto-apply. Every generated Terraform fileset is a starter; inspect `diagnostics`, `deferred`, and `TODO(dodeploy)` comments first.

## Capability manifest

```bash
rust/target/release/dodeploy capabilities --json
```

```json
{
  "schemaVersion": "1.0",
  "command": "capabilities",
  "version": "0.6.0",
  "providers": [
    {"id": "aws", "targets": ["fargate", "apprunner", "ec2"]},
    {"id": "gcp", "targets": []},
    {"id": "azure", "targets": []}
  ],
  "budgets": ["cheapest", "balanced", "production"],
  "commands": ["analyze", "generate", "doctor", "capabilities", "mcp"]
}
```

Only AWS currently exposes explicit target choices. GCP and Azure report empty `targets` arrays and render Cloud Run / Container Apps respectively.

## One-shot spec

`generate --spec <file|->` reads ProjectIR JSON (file or stdin), implies non-interactive mode, and conflicts with a Compose `PATH`. `--provider` overrides `meta.provider`; `--budget` overrides `meta.budget`; `--name` is not used. Required: top-level `meta.name`. `--spec -` reads stdin. Unknown fields in any ProjectIR object are rejected, including nested objects passed through MCP; the error gives the field path and, when possible, a suggested correction. Maps such as `env` accept arbitrary keys. Specs use the same credential detection as Compose files; see [Security model](security.md#secret-handling).

Example spec:

```json
{
  "meta": {
    "name": "demo",
    "provider": "aws",
    "region": "us-east-1",
    "budget": "balanced",
    "source": "compose"
  },
  "compute": [
    {
      "name": "api",
      "source": "compose",
      "kind": "web",
      "target": "fargate",
      "image": "nginx:1.27-alpine",
      "ports": [
        {"container": 80, "host": 8080, "protocol": "tcp", "public": true}
      ],
      "env": {"LOG_LEVEL": "info"},
      "secrets": [],
      "dependsOn": ["db"]
    }
  ],
  "datastores": [
    {"name": "db", "engine": "postgres", "version": "16", "detected": true}
  ],
  "storage": [],
  "network": {
    "vpcCidr": "10.0.0.0/16",
    "availabilityZones": 2,
    "publicIngress": true,
    "loadBalancer": "application",
    "serviceDiscovery": true,
    "securityGroupRules": [
      {"from": "api", "to": "db", "port": 5432}
    ]
  }
}
```

Schema fields (camelCase JSON):

| Object | Required | Defaults / notes |
| --- | --- | --- |
| `meta` | `name` | `region: "us-east-1"`, `source: "compose"` (`compose`\|`interview`\|`mixed`), `provider: "aws"` (`aws`\|`gcp`\|`azure`), `budget: "balanced"` (`cheapest`\|`balanced`\|`production`). |
| `compute[]` | `name`, `source`, `kind` | `kind`: `web`\|`worker`\|`cron`\|`stateful`. `target`: `fargate`\|`apprunner`\|`ec2` (AWS); optional `image`, `buildContext`, `cpu`, `memoryMb`, `command` (string[]), `entrypoint` (string[]), `healthcheck` (`command`, `intervalSeconds`, `timeoutSeconds`, `retries`). Defaults: `ports: []`, `env: {}`, `secrets: []`, `dependsOn: []`. |
| `compute[].ports[]` | `container` | 1–65535. Optional `host`; `protocol: "tcp"` default; `public: false` default. |
| `datastores[]` | `name`, `engine`, `detected` | `engine`: `postgres`\|`mysql`\|`redis`\|`mongodb`\|`other`; optional `version`. |
| `storage[]` | `name`, `kind`, `source` | `kind`: `shared-volume`\|`local-volume`\|`static-assets`\|`uploads`; `sharedBy: []` default; optional `sizeGb`. |
| `network` | optional object | Omitting it uses `NetworkIR::default()` (VPC CIDR `10.0.0.0/16`, 2 AZs, no public ingress/service discovery/LB/rules). If present, provide **all** listed fields; it is not derived from compute/datastores. |

The spec is not run through the Compose interview. Supply IDs/dependencies explicitly (`network.securityGroupRules` for dependency ingress, `network.serviceDiscovery` for discovery, `target` for AWS run targets). Renderer limitations still apply; see [providers.md](providers.md).

See [Compose resolution and input validation](architecture.md#compose-resolution-and-input-validation) for interpolation, network aliases, external services, and validation rules.

## Preview, then write

```bash
# Validate and preview; creates no files and no output directory.
rust/target/release/dodeploy generate --spec spec.json --preview --json

# Stream from stdin.
rust/target/release/dodeploy generate --spec - --preview --json < spec.json

# Render with recommendations only (human output), no write.
rust/target/release/dodeploy generate --spec spec.json --preview

# Write files after reviewing the preview.
rust/target/release/dodeploy generate --spec spec.json --out dodeploy-infra --json
```

Preview JSON includes `files` (names), `preview` (map filename → full HCL text), `deferred`, `diagnostics`, `recommendations`, `provider`, and `status`. A useful compact inspection:

```bash
rust/target/release/dodeploy generate --spec spec.json --preview --json \
  | jq '{status, provider, files, deferred, diagnostics, recommendations: [.recommendations[].ruleId]}'
```

Writing the same spec without `--preview` returns `preview` omitted/absent and `files` as the written names. `--out` defaults to `dodeploy-infra`. If any render diagnostic has severity `error`, nothing is written and exit is `1`. `status` is `deferred` (exit `0` unless a strict check is requested) when rendered files contain `TODO(dodeploy)` or diagnostics report manual requirements; otherwise `success`. Existing output is protected by `.dodeploy-manifest.json`; see [Generated Terraform](generated-terraform.md#write-preview-and-error-behavior).

## NDJSON interview transcript

Use NDJSON only when requirements need clarification; for known inputs prefer `--spec`. `--protocol ndjson` implies the interview when no spec is supplied, works on piped stdin/stdout, and may be combined with `--json` (only protocol events are emitted). The wire format is one JSON object per line; examples below are pretty-printed for readability.

```bash
rust/target/release/dodeploy generate \
  --name demo --provider aws --budget cheapest \
  --protocol ndjson --json
```

Server emits a question, client answers with the same `id`, and the server continues. Representative transcript (from a real run):

```json
{
  "type": "question",
  "id": "region",
  "kind": "text",
  "prompt": "Region?",
  "why": "Sets the cloud region for all generated provider resources and defaults.",
  "details": [
    "Defaults adapt to the provider: AWS us-east-1, GCP us-central1, Azure eastus.",
    "Leave blank to keep the shown default."
  ],
  "default": "us-east-1",
  "state": {
    "budget": "cheapest", "datastores": 0, "name": "demo", "provider": "aws",
    "region": "us-east-1", "services": 0, "source": "interview", "storage": 0
  }
}
```

Client writes (single line on the wire):

```json
{"type":"answer","id":"region","value":""}
```

Later question for the example service:

```json
{
  "type": "question",
  "id": "service-port",
  "kind": "text",
  "prompt": "Container HTTP port for \"api\"?",
  "why": "Sets the public container/host port used by the service, generated load balancer listener and ingress security group.",
  "details": [
    "Must be an integer from 1 to 65535 (no leading zeros or spaces).",
    "The same number is used for container and host ports on a public web service."
  ],
  "state": {
    "budget": "cheapest", "datastores": 0, "name": "demo", "provider": "aws",
    "region": "us-east-1", "services": 0, "source": "interview", "storage": 0
  }
}
```

```json
{"type":"answer","id":"service-port","value":"8080"}
```

The run finishes with a result event (schema identical to the CLI envelope, with `"type":"result"` added):

```json
{
  "type": "result",
  "schemaVersion": "1.0",
  "command": "generate",
  "status": "success",
  "provider": "aws",
  "diagnostics": [],
  "recommendations": [],
  "files": ["providers.tf", "variables.tf", "network.tf", "compute.tf", "data.tf", "outputs.tf", "ec2.tf"],
  "deferred": []
}
```

(Result arrays above are abbreviated; a real result includes diagnostics/recommendations from the render.) Select questions add `options`: `[{value, label, hint?, description?}]`. Confirm questions add a boolean `default`. Invalid answers produce `{"type":"error","id":"...","code":"interview.invalid_answer","message":"...","hint":"..."}` followed by the same question again; EOF emits `interview.eof` plus an error result and exits `1`; sending `{"type":"cancel"}` emits `interview.cancelled` plus an error result and exits `1`. Full rules and question catalog: [interview.md](interview.md).

## MCP server

```bash
rust/target/release/dodeploy mcp
```

Synchronous stdio server, one newline-delimited JSON-RPC 2.0 message per line in and out. Notifications receive no response. Methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`. Supported protocol version is `2024-11-05`; `initialize` returns the requested version when supported, otherwise returns `2024-11-05`, rejects non-string `protocolVersion` with JSON-RPC `-32602`, and advertises `capabilities: {tools: {}, resources: {}}`, `serverInfo: {name: "dodeploy", version: "0.6.0"}`.

Initialize request:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"agent","version":"1"}}}
```

Response (actual shape):

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "protocolVersion": "2024-11-05",
    "capabilities": {"tools": {}, "resources": {}},
    "serverInfo": {"name": "dodeploy", "version": "0.6.0"}
  }
}
```

Follow with the notification (no response):

```json
{"jsonrpc":"2.0","method":"notifications/initialized"}
```

### Tools

| Tool | Arguments | Result |
| --- | --- | --- |
| `dodeploy_capabilities` | none | Text containing the capability manifest JSON. |
| `dodeploy_analyze` | `path` (required string), `provider` (`aws`\|`gcp`\|`azure`, default `aws`) | Text containing `analyze` envelope JSON. |
| `dodeploy_generate` | `path` or `spec` (exactly one), optional `provider`, `budget`, `out`, `preview` (bool), `force` (bool), `strictProduction` (bool), `allowProviderChange` (bool), `region`, `previousOut`, `settings` | Text containing `generate` envelope JSON. `force` permits overwriting protected output files; `strictProduction` returns `isError: true` with the deferred result if manual requirements remain. Previews by default; writes only when non-empty `out` is supplied unless `preview: true`. Empty/whitespace `out` is rejected. |
| `dodeploy_doctor` | optional `path` | Text containing `doctor` envelope JSON with `checks`. Critical failure returns `isError: true` with the envelope text. |

Every tool schema sets `additionalProperties: false`, including nested ProjectIR objects. Unknown arguments are rejected before generating or writing, with a suggested correction when possible. Maps such as `env` still accept arbitrary variable names.

Call `dodeploy_capabilities`:

```json
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"dodeploy_capabilities","arguments":{}}}
```

Response text field contains the manifest:

```json
{
  "jsonrpc": "2.0",
  "id": 2,
  "result": {
    "content": [
      {
        "type": "text",
        "text": "{\"schemaVersion\":\"1.0\",\"command\":\"capabilities\",\"version\":\"0.6.0\",\"providers\":[{\"id\":\"aws\",\"targets\":[\"fargate\",\"apprunner\",\"ec2\"]},{\"id\":\"gcp\",\"targets\":[]},{\"id\":\"azure\",\"targets\":[]}],\"budgets\":[\"cheapest\",\"balanced\",\"production\"],\"commands\":[\"analyze\",\"generate\",\"doctor\",\"capabilities\",\"mcp\"]}"
      }
    ]
  }
}
```

Preview a spec through MCP (the response's `content[0].text` is the JSON envelope; its `preview` object holds every generated file):

```json
{
  "jsonrpc": "2.0",
  "id": 3,
  "method": "tools/call",
  "params": {
    "name": "dodeploy_generate",
    "arguments": {
      "spec": {
        "meta": {"name": "demo"},
        "compute": [
          {"name": "api", "source": "compose", "kind": "web", "image": "nginx:1.27-alpine"}
        ]
      }
    }
  }
}
```

To write through MCP, add `"out": "dodeploy-infra"` without `"preview": true`. With a Compose `path` and no `provider`, MCP defaults to `aws`; with a spec and no provider, the spec's `meta.provider` default applies. Tool/domain failures return a JSON-RPC success result with `isError: true` and envelope JSON in `content[0].text` (for example provider unknown, missing path/spec, preview/write errors). JSON-RPC protocol errors use standard codes: `-32700` parse error, `-32600` invalid request, `-32601` method not found, `-32602` invalid params or unknown tool, `-32002` unknown resource.

Resource list contains only `dodeploy://capabilities` (`name: "capabilities"`, `mimeType: "application/json"`):

```json
{"jsonrpc":"2.0","id":4,"method":"resources/list"}
{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"dodeploy://capabilities"}}
```

`resources/read` returns `contents: [{uri, mimeType, text}]` with the manifest JSON in `text`.

## Token and performance tips

- Request `capabilities` once per session (or cache the MCP resource); it is small and deterministic. Do not poll it per generation.
- Prefer one-shot `--spec --preview --json` over conversational NDJSON when requirements are already known. It avoids the multi-turn question loop and needs no TTY.
- `generate --json` includes `recommendations`, `diagnostics`, and `deferred`; a separate `analyze` call is optional if you only need output, though `analyze` is cheaper for inspecting a Compose file before writing a spec.
- Previews embed full HCL text and consume context. Use `jq` on the CLI to extract `files`, `deferred`, and diagnostic summaries before requesting/writing full files; write with `--out` only after review.
- For MCP, `dodeploy_generate` without `out` never mutates disk. Pass `preview: true` explicitly if you also supply `out` while still deciding.
- Use `--spec -` to pipe JSON without a temporary spec file; use file paths after the spec exists to avoid resending it in each call.
- NDJSON and MCP handle one request/answer at a time on stdin; send sequentially and match the question `id`. Keep answers minimal; reject/repair invalid answers locally rather than looping malformed input.
- The CLI is a local native process with no network or async runtime in Rust. No performance claims are made here; `scripts/bench.mjs` measures startup and small-fixture generation if you need numbers on your hardware.

## Guardrails and caveats

- Treat generated output as code to review. Do not run `terraform apply` without human approval and a reviewed plan.
- Never place secret values in a spec's `env` if you plan to share the spec or preview. AWS/GCP/Azure deliver declared secrets through provider secret stores, environment references, or file mounts and report manual requirements where needed, but non-secret env values are inlined into HCL and preview/JSON results can contain them. Use `secrets` for key names only and wire real values externally.
- Respect `TODO(dodeploy)` comments, `deferred` entries, and non-error `diagnostics` (warnings/info). A `status: "success"` does not mean every runtime detail is implemented.
- Rust is the implementation and **0.6.0 is the current published release** on GitHub Releases, npm, GitHub Packages, and Homebrew; the TypeScript oracle is retired. See [install.md](install.md) for downloads, release assets, and Homebrew tap setup.
