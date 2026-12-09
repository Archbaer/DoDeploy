# Architecture

DoDeploy is a local CLI with one normalized ProjectIR and three provider-specific rule/render implementations. The shipped TypeScript implementation in `src/` is the release and parity oracle; the Rust rewrite in `rust/` mirrors it and adds agent-facing surfaces. There is no server, database, cloud SDK, or background runtime.

## Component flow

```mermaid
flowchart TD
  subgraph Inputs
    Y[docker-compose.yaml]
    SPEC[ProjectIR JSON --spec]
    ANS[TTY / NDJSON answers]
  end
  Y --> P[Compose parse + schema validation]
  P --> N[Normalize to ProjectIR + warnings + derive network]
  N --> IR[ProjectIR]
  SPEC --> IR
  ANS --> INT[Interview orchestration] --> IR
  IR --> REC[Provider recommendation rules]
  IR --> REN[Provider Terraform renderers]
  REC --> RES[CommandResult envelope]
  REN --> DIAG[Diagnostics]
  REN --> FILES[IndexMap filename → HCL]
  FILES --> DEF[Scan TODO dodeploy lines → deferred]
  FILES -->|write| DISK[dodeploy-infra/*.tf]
  FILES -->|preview| PREV[preview map]
  DIAG --> RES
  DEF --> RES
  FILES --> RES
  PREV --> RES
  RES --> CLI[Human output or one-line JSON / NDJSON result event]
  RES --> MCP[MCP tools/call result text]
```

Deterministic ordering is a design requirement: provider rules run in fixed order, files are inserted in fixed order (`IndexMap`), HCL attributes are aligned consistently, and JSON results contain no timestamps or temporary paths. These properties are pinned by the golden opaque-output corpus.

## Module layout

| Concern | TypeScript (shipped oracle) | Rust (parity phase) |
| --- | --- | --- |
| CLI entry / dispatch | `src/bin.ts`, `src/cli.ts` | `rust/src/main.rs` |
| Result envelope / diagnostics | `src/cli-result.ts`, `src/ir/result.ts` | `rust/src/result.rs` |
| Compose parse / validate / normalize | `src/compose/*.ts` | `rust/src/compose.rs` |
| ProjectIR schema and network derivation | `src/ir/*.ts` | `rust/src/ir.rs` |
| Recommendation rules | `src/rules/engine.ts` + `src/providers/*/rules/*.ts` | `recommendations()` in `rust/src/providers/*.rs` |
| Renderers / HCL helpers | `src/providers/*/render.ts`, `src/render/*` | `rust/src/providers/*.rs`, `rust/src/hcl.rs` |
| Fileset write | `src/render/write.ts` | `rust/src/write.rs` |
| Generate orchestration | `src/generate.ts` | `rust/src/generate.rs` |
| Interview catalog / drivers | `src/interview/*.ts` | `rust/src/interview/*.rs` |
| Doctor | `src/doctor.ts` | `rust/src/doctor.rs` |
| Agent surfaces | — | `rust/src/capabilities.rs`, `rust/src/mcp.rs`, spec/preview/protocol in `generate.rs`/`main.rs` |
| Tests / parity harness | `tests/**/*.test.ts`, `scripts/golden-parity.mjs` | inline `#[cfg(test)]` modules, `tests/golden` shared corpus |

## Pipeline

1. **Input selection.** Compose path → parse/validate/normalize. ProjectIR spec (Rust) → read file/stdin and deserialize JSON with defaults. No Compose path in interview → construct an interview-sourced empty IR with project name (`--name`, default `app`).
2. **Compose validation.** YAML parsed with merge-key support; top-level `services` required and non-empty; each service validates `image`/`build`, `ports` short and long forms, `environment` map/sequence, `volumes`, `depends_on` list/map keys, `healthcheck`, `command`/`entrypoint`, `profiles`, `deploy.resources.limits` CPU/memory, and basic network/volume shapes. Invalid YAML/shape returns stage `parse` errors.
3. **Normalization.**
   - Services with non-empty `profiles` are ignored with a normalization warning (only default-profile services are deployed).
   - Service images whose basename is `postgres`, `mysql`/`mariadb`, `redis`, or `mongo`/`mongodb` are treated as datastore nodes, not compute; tag becomes version.
   - Public host port mapping makes a compute unit `web`; otherwise `worker`. Ports normalize host/container/protocol/public and warn/skip ranges or non-wildcard host IPs.
   - Env keys matching secret heuristics (`PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, `CRED`) are tracked in `secrets`; values are retained in IR but renderers omit token-key env entries.
   - Named top-level volumes referenced by services become `shared-volume` storage nodes with `sharedBy`; bind/unnamed mounts warn and are not mapped.
   - Dependencies, datastore port map (5432/3306/6379/27017), and public ingress derive `NetworkIR` security group rules, `publicIngress`, `loadBalancer`, and `serviceDiscovery`.
   - CPU/memory limits and healthcheck durations parse with warnings on invalid values; normalized IR is validated; project name defaults to `app`.
4. **Interactive edits or spec.** Interview drivers edit the IR and derive the network again. Spec JSON is deserialized directly; defaults fill missing meta fields and omit network defaults if the object is absent. Specs must provide explicit targets, dependencies/security rules, and network flags they need.
5. **Provider selection and rules.** CLI `--provider`/`--budget` override IR values (non-interactive Compose requires provider; spec uses its meta default unless overridden). Recommendations are computed from provider rule order with no cloud calls.
6. **Rendering.** The provider renderer builds files and diagnostics from the IR. Secret keys are omitted from env blocks; unsupported states/sections become warnings + TODO lines. Duplicate service labels after Terraform sanitization produce an error diagnostic and abort generation before writes/preview.
7. **Deferred scan.** Any line containing `TODO(dodeploy)` across rendered files is trimmed into `deferred`; non-empty sets status `deferred`.
8. **Preview or write.** Preview returns the map without touching disk. Otherwise `write_tf_fileset` creates the output directory and writes each file, collecting write errors.
9. **Result.** CLI prints human text or one-line JSON (`schemaVersion: "1.0"`). In protocol mode JSON `result` events prefix `type: "result"`; MCP tools wrap the same JSON in text content, with domain errors as `isError: true`.

## ProjectIR

The cloud-neutral IR is camelCase JSON and shared schema across TS/Rust:

- `meta`: `name`, `region`, `source`, `provider`, `budget`.
- `compute[]`: service name/source/kind, optional AWS `target`, image/buildContext, ports, cpu/memoryMb, env map, secret key list, command/entrypoint arrays, optional healthcheck, dependsOn.
- `datastores[]`: name, engine, optional version, detected.
- `storage[]`: name, kind (`shared-volume`, `local-volume`, `static-assets`, `uploads`), source, sharedBy, optional sizeGb.
- `network`: `vpcCidr`, `availabilityZones`, `publicIngress`, `loadBalancer`, `serviceDiscovery`, `securityGroupRules` (`from`, `to`, `port`).

Renderers use only parts of `network` and some sizing options default or are hard-coded. See [providers.md](providers.md) and [agent-guide.md](agent-guide.md) for exact use/defaults.

## Interview subsystem (Rust)

All drivers implement one synchronous trait (`ask_text`, `ask_select`, `ask_confirm`) over the shared `Question` metadata model (`id`, `kind`, `prompt`, `why`, `details`, `options`, `default`, `state`):

- `ClackDriver`: local TTY prompts via `cliclack`; explains `why` and `details` on stderr; cancellation maps to exit 130.
- `NdjsonDriver`: emits question/error JSON lines on stdout, reads answer JSON lines; loops invalid answers; handles EOF/cancel with structured errors and final error result.
- `ScriptedDriver`: deterministic test driver recording prompts/questions.

`run_interview` selects greenfield vs Compose-adaptive flow, collects services/datastores/storage/dependencies, re-derives network, validates non-empty names, and (greenfield only) asks `final-review`. Drivers do not contain provider recommendations or rendering logic. See [interview.md](interview.md).

## Agent surfaces

- **Capabilities manifest:** static JSON version/providers/targets/budgets/commands. Used by CLI, MCP resource `dodeploy://capabilities`, and MCP tool.
- **Spec/preview:** non-interactive ProjectIR entry and render-without-write. Preview never creates the output directory; write requires normal generate path.
- **NDJSON protocol:** streaming interview for clients without a TTY.
- **MCP server:** synchronous newline-delimited JSON-RPC 2.0 over stdio (no async runtime). Methods `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`. Tools reuse the same capability/analyze/generate/doctor code. Preview defaults on; write requires `out` unless `preview: true`. Resource exposes the capability manifest.

## TypeScript oracle and parity

The TypeScript CLI is still present in `src/` and is the current npm release. Its frozen `--json` outputs and generated Terraform files form `tests/golden/cases.json` (78 cases); both TS and Rust runners compare stdout, stderr, exit code, and output trees byte-for-byte (only YAML parser prose normalized for `analyze-bad-yaml`). CI runs Rust `fmt`, `clippy -D warnings`, `cargo test --locked`, release build, and the Rust golden runner. The Rust suite has 56 tests.

Excluded from goldens because they are environment- or runtime-dependent: `doctor`, help/banner/version text, and interactive TTY behavior. See [testing.md](testing.md).

Cutover is pending: Rust release assets/workflow and Homebrew template exist but the TypeScript npm release remains the shipped path, with macOS signing/notarization and tap publication as open release caveats. See [ci.md](ci.md) and [install.md](install.md).

## Local-only boundary

Runtime dependencies: Node standard library/CLI packages for TS, or Rust crates (serde, clap, cliclack, indexmap, serde_yaml_ng) for Rust. Neither implementation includes an HTTP client or cloud SDK. Network access is only needed for installing packages/toolchains, fetching Terraform providers when you run Terraform, or release/installer downloads. `doctor` invokes the local `terraform version` command only to report availability.
