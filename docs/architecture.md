# Architecture

DoDeploy is a local CLI with one normalized ProjectIR and three provider-specific rule/render implementations, implemented in Rust under `rust/`. There is no server, database, cloud SDK, or background runtime.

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

| Concern | Location |
| --- | --- |
| CLI entry / dispatch | `rust/src/main.rs` |
| Result envelope / diagnostics | `rust/src/result.rs` |
| Compose parse / validate / normalize | `rust/src/compose/` modules |
| ProjectIR schema and network derivation | `rust/src/ir.rs` |
| Topology/URL/healthcheck/secret-file helpers | `rust/src/topology.rs` |
| Recommendation rules | `recommendations()` in `rust/src/providers/{aws/*,gcp,azure}.rs` |
| Renderers / HCL helpers | `rust/src/providers/{aws/*,gcp,azure}.rs`, `rust/src/hcl.rs` |
| Fileset write | `rust/src/write.rs` |
| Generate orchestration | `rust/src/generate.rs` |
| Interview catalog / drivers | `rust/src/interview/*.rs` |
| Doctor | `rust/src/doctor.rs` |
| Agent surfaces | `rust/src/capabilities.rs`, `rust/src/mcp.rs`, spec/preview/protocol in `generate.rs`/`main.rs` |
| Tests / parity harness | inline `#[cfg(test)]` modules, `tests/terraform/*.test.mjs`, `scripts/golden-parity.mjs`, `tests/golden` frozen corpus |

## Pipeline

1. **Input selection.** Compose path → parse/validate/normalize. ProjectIR spec (Rust) → read file/stdin and deserialize JSON with defaults. No Compose path in interview → construct an interview-sourced empty IR with project name (`--name`, default `app`).
2. **Compose validation.** YAML parsed with merge-key support; top-level `services` required and non-empty; each service validates `image`/`build`, `ports` and `expose` short/long forms, `environment` and `labels` map/sequence, `env_file`, service and top-level `secrets`, `volumes`, `depends_on` list/map keys, `healthcheck`, `command`/`entrypoint`, `profiles`, `deploy.resources.limits` CPU/memory, and basic network/volume shapes. Invalid YAML/shape returns stage `parse` errors.
3. **Normalization.**
   - Services with non-empty `profiles` are ignored with a normalization warning (only default-profile services are deployed).
   - Service images whose basename is `postgres`, `mysql`/`mariadb`, `redis`, or `mongo`/`mongodb` are treated as datastore nodes, not compute; tag becomes version. Datastore env (`POSTGRES_USER`/`POSTGRES_DB`, MySQL/Mongo equivalents) is captured in `datastoreContracts` so later renders reconcile database identity.
   - Published and `expose` ports normalize host/container/protocol/public and warn/skip ranges or non-wildcard host IPs. A compute unit is `web` when it has any port/`expose`, an HTTP healthcheck path, `HEALTHCHECK_PATH`, or is referenced by another service's URL env; otherwise `worker`. Labels `dodeploy.role` (`web`/`worker`) and `dodeploy.ingress` (`true`/`false`) override inference.
   - Env keys matching secret heuristics (`PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, `CRED`) or Docker secret file contracts (`*_FILE=/run/secrets/<name>`) are tracked in `secrets`; values are retained in IR but renderers omit token-key env entries.
   - Named top-level volumes referenced by services become `shared-volume` storage nodes with `sharedBy`; bind/unnamed mounts warn and are not mapped.
   - Dependencies, URL/DSN env references to other services/datastores, datastore port map (5432/3306/6379/27017), and public ingress derive `NetworkIR` security group rules, `publicIngress`, `loadBalancer`, and `serviceDiscovery`.
   - Invalid CPU/memory limits and healthcheck durations cause errors; normalized IR is validated; project name defaults to `app`.
4. **Interactive edits or spec.** Interview drivers edit the IR and derive the network again. Spec JSON is deserialized directly and unknown fields in any ProjectIR object are rejected with the field path and a suggested correction; arbitrary keys remain allowed in maps such as `env`; defaults fill missing meta fields and omit network defaults if the object is absent. Specs must provide explicit targets, dependencies/security rules, and network flags they need.
5. **Provider selection and rules.** CLI `--provider`/`--budget` override IR values (non-interactive Compose requires provider; spec uses its meta default unless overridden). Recommendations are computed from provider rule order with no cloud calls.
6. **Rendering.** The provider renderer builds files and diagnostics from the IR. Secret keys are omitted from env blocks; unsupported states/sections become warnings + TODO lines. Duplicate service labels after Terraform sanitization produce an error diagnostic and abort generation before writes/preview.
7. **Deferred scan.** Shared generation adds registry outputs when registries exist. Any line containing `TODO(dodeploy)` across rendered files is trimmed into `deferred`, together with explicit manual-requirement diagnostics. `--strict-production` adds warnings and shared production requirements. A non-empty list sets status `deferred`.
8. **Preview or write.** Preview returns the map without touching disk. Otherwise `write_tf_fileset` checks `.dodeploy-manifest.json`, protects modified and untracked files, stages changes, removes obsolete generated files, and restores previous files if a write fails.
9. **Result.** CLI prints human text or one-line JSON (`schemaVersion: "1.0"`). In protocol mode JSON `result` events prefix `type: "result"`; MCP tools wrap the same JSON in text content, with domain errors as `isError: true`.

## Compose resolution and input validation

These rules apply to AWS, GCP, and Azure.

### Interpolation

Compose values are interpolated before validation. The process environment takes precedence over the `.env` file beside the Compose file. Supported syntax is `$VAR`, `${VAR}`, `${VAR:-default}`, `${VAR-default}`, `${VAR:?error}`, `${VAR?error}`, `${VAR:+replacement}`, and `${VAR+replacement}`, including nested expressions. `$$` produces a literal `$`; use it for variables that the container's shell should expand at runtime. Bare environment entries inherit values from the process environment or `.env`. The same interpolation applies to `env_file`, except for single-quoted values and files in `raw` format.

Missing variables and malformed expressions produce deferred items that identify the location and variable name without printing values. A missing required variable (`?` or `:?`) stops generation. Environment values derived from credentials are marked as secrets. Interpolating a credential into a command, entrypoint, health check, image, or label is an error. JSON specs are treated as literal values.

### Network aliases

DoDeploy reads `services.<name>.networks.<network>.aliases` and replaces unambiguous aliases with the corresponding service name in URL hosts, host and address variables, commands, entrypoints, and health checks. Aliases on networks shared with the calling service take precedence. If an alias identifies more than one service, or conflicts with another service's name, the reference remains unchanged and produces a deferred item.

### Dependencies and connections

Every `depends_on` or `dependsOn` entry, security-group endpoint, and storage sharing entry must refer to a service in the project or an explicitly declared external service. Declare external services in a Compose file with a top-level extension:

```yaml
x-dodeploy-external-services:
  - shared-cache
```

Compose `external_links` also declare external services. In a JSON spec, use the top-level array `"externalServices": ["shared-cache"]`. Declaring an external service does not provision it or create network access to it.

Cycles in explicit Compose startup dependencies are errors. JSON specs produce a warning for startup cycles. Cycles formed by runtime connections, such as two services calling each other's URLs, are allowed.

After rendering, an internal connection that still refers to its original Compose host, or to an unknown internal host, is reported as a deferred item. This includes URLs, hostname variables, and `host:port` values. Fully qualified external domains, IP addresses, and declared external services are not treated as unknown internal services.

### Validation

Malformed ports, resource limits, health checks, and environment variable names stop generation before output is written. Diagnostics for malformed ports, memory limits, and health-check durations omit the supplied value. Environment variable names may contain ASCII letters, digits, underscores, dots, and hyphens. Unsupported Compose fields produce warnings naming the fields; `x-` extension fields are ignored without warnings. Port ranges and SCTP ports produce deferred items.

`meta.region` must match the selected provider's syntax, for example `us-east-1` for AWS, `us-central1` for GCP, or `eastus` for Azure. This checks syntax without querying the cloud provider. The existing default `us-east-1` is still replaced with the destination provider's default when generating for GCP or Azure.

Image digests must use `sha256`, `sha384`, or `sha512` followed by the corresponding number of lowercase hexadecimal characters (64, 96, or 128). A database image specified only by digest produces a warning because DoDeploy cannot infer the database version and uses the engine's default version.

## ProjectIR

The cloud-neutral IR is camelCase JSON:

- `meta`: `name`, `region`, `source`, `provider`, `budget`.
- `compute[]`: service name/source/kind, optional AWS `target`, image/buildContext, ports, cpu/memoryMb, env map, secret key list, command/entrypoint arrays, optional healthcheck, dependsOn, optional secretMounts (`source`, absolute `target`).
- `datastores[]`: name, engine, optional version, detected.
- `storage[]`: name, kind (`shared-volume`, `local-volume`, `static-assets`, `uploads`), source, sharedBy, optional sizeGb.
- `network`: `vpcCidr`, `availabilityZones`, `publicIngress`, `loadBalancer`, `serviceDiscovery`, `securityGroupRules` (`from`, `to`, `port`).
- `externalServices[]` (optional): names of services managed outside this project that dependencies, security-group rules, and connections may reference.
- `datastoreContracts[]` (optional): datastore `name`, optional `username` and `database` derived from Compose datastore env; reconciled with application connection URLs by provider helpers.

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
- **MCP server:** synchronous newline-delimited JSON-RPC 2.0 over stdio (no async runtime). Methods `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`. Tools reuse the same capability/analyze/generate/doctor code. Each tool schema sets `additionalProperties: false`; unknown arguments and unknown nested spec fields are rejected before execution. Preview defaults on; write requires `out` unless `preview: true`. Resource exposes the capability manifest.

## Golden parity

The 78 cases in `tests/golden/cases.json` freeze reviewed Rust CLI behavior. `scripts/golden-parity.mjs` compares stdout, stderr, exit code, and output trees byte-for-byte against the snapshots (only YAML parser prose normalized for `analyze-bad-yaml`). CI runs Rust `fmt`, `clippy -D warnings`, `cargo test --locked` (272 tests), `cargo llvm-cov` line gate (80%), release build, golden parity, and benchmark smoke.

Excluded from goldens because they are environment- or runtime-dependent: `doctor`, help/banner/version text, and interactive TTY behavior. See [testing.md](testing.md).

Rust release assets/workflow and Homebrew formula are the primary distribution; the npm package wraps the platform Rust binaries. macOS signing/notarization remains pending. See [ci.md](ci.md) and [install.md](install.md).

## Local-only boundary

Runtime dependencies: Rust crates (serde, clap, cliclack, indexmap, yaml_serde). Node.js is used only for the npm wrapper and development/CI scripts. No implementation includes an HTTP client or cloud SDK. Network access is only needed for installing packages/toolchains, fetching Terraform providers when you run Terraform, or release/installer downloads. `doctor` invokes the local `terraform version` command only to report availability.
