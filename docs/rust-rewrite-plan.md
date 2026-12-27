# DoDeploy Rust Rewrite Plan

**Status:** Historical plan (written 2026-12-15) for the completed Rust cutover. The TypeScript oracle has been retired, Rust is the sole implementation, and the current published release is 0.6.0. Version targets in this plan refer to that historical cutover; `schemaVersion` remains `1.0`.
**Goal:** Replace the TypeScript CLI with one fast, low-overhead Rust binary whose primary interfaces are the human terminal, the `dodeploy` CLI, JSON/NDJSON, and MCP. Preserve current generation correctness while making the tool first-class for LLM agents.

## 1. Principles

1. **Parity before features.** Port existing behavior first; only then expand the option surface.
2. **Agent-first contract.** Stable JSON, schemas, exit codes, and capability discovery are product surface, not a wrapper.
3. **Single source of truth.** One pipeline, one question catalog, one capability registry. CLI, interactive UI, JSONL interview, and MCP call the same functions.
4. **Lean by default.** One binary, synchronous I/O, no async runtime, no HTTP server, no duplicate handlers or speculative abstractions.
5. **Golden output parity is a norm.** Exact fixtures gate every port step and remain the regression suite after cutover.
6. **Safety stays local.** No cloud API calls, no credential handling, no secret values in output, no partial writes.
7. **Measure speed.** Rust startup and generation are budgeted and benchmarked, not assumed.

## 2. Target user experience

Binary name: `dodeploy`. No Node runtime required.

```bash
# Human
dodeploy
dodeploy generate                         # explanatory interview
dodeploy generate docker-compose.yaml --provider aws
dodeploy analyze docker-compose.yaml --provider aws

# Agent / automation
dodeploy capabilities --json
dodeploy generate --spec app.json --provider aws --budget balanced --preview --json
dodeploy generate --spec app.json --provider aws --budget balanced --json
dodeploy generate --interview --protocol ndjson
dodeploy mcp
```

### Command surface

| Command | Purpose | Main flags |
|---|---|---|
| `analyze [path]` | Parse, normalize, recommend, explain findings | `--provider`, `--json`, `--explain`, `--verbosity` |
| `generate [path]` | Compose or spec to Terraform | `--provider`, `--budget`, `--out`, `--name`, `--spec`, `--preview`, `--json`, `--no-interview`, `--protocol ndjson`, `--verbosity`, `--fail-on-deferred` |
| `doctor [path]` | Check binary, Terraform, Compose file | `--json` |
| `capabilities` | Machine-readable provider, option, limitation, and command catalog | `--json` |
| `schema [name]` | JSON Schema for `ir`, `result`, `interview`, `capabilities` | `--json` |
| `mcp` | Stdio MCP server exposing shared tools/resources | none |

Rules:

- Bare `dodeploy` keeps banner + help.
- `--json`/`--protocol` imply non-interactive. Never block on a prompt with redirected stdin.
- Data goes to stdout; diagnostics/logging go to stderr. No colors/animations outside TTY.
- `--preview`/`--dry-run` returns rendered files and diagnostics without writing.
- Existing output-directory collision refusal stays; add explicit `--force` only if requested.
- `--fail-on-deferred` returns non-zero when generated output contains `TODO(dodeploy)`.
- Exit code contract: `0` success or deferred (matching current behavior), `1` input/rules/render/write error, `2` CLI usage error. Document in `docs/cli-reference.md` and JSON `status` is always authoritative.

## 3. Agent-first design

Agents are a primary user, not an afterthought. Provide three speeds of interaction.

### 3.1 One-shot declarative path (fastest)

`generate --spec <file|->` accepts the same JSON IR used by the pipeline. No prompts, one process, deterministic output.

- Validate against published IR schema; errors carry `fieldPath`, code, expected value, hint.
- `--preview` returns `{files, diagnostics, recommendations, deferred}` without filesystem side effects.
- `--verbosity minimal|normal|full` controls JSON size:
  - `minimal`: IDs, status, codes, file names, counts, required fields.
  - `normal` (default for agents): diagnostics with hints, recommendation reasons, option descriptions.
  - `full`: examples, provider notes, docs references, alternative tradeoffs.
- Stable deterministic ordering for maps, diagnostics, recommendations, files. No timestamps/random IDs.
- Every error includes `hint` and `docsRef` where possible.

### 3.2 Streaming machine interview

`generate --interview --protocol ndjson` keeps one process alive and exchanges line-delimited JSON on stdout/stdin.

```json
{"type":"question","id":"compute.aws.target","prompt":"Run target for api?","why":"Determines cost, scaling, and load-balancer wiring.","options":[{"value":"fargate","label":"ECS Fargate","description":"Managed containers + ALB.","costTier":"high","available":true},{"value":"ec2","label":"EC2 box","description":"Single VM running Docker.","costTier":"low","available":true}],"default":"fargate","details":{"providerNotes":["Requires pushed image for App Runner"],"limitations":[]},"validation":{"type":"enum"},"state":{"service":"api"}}
{"type":"answer","id":"compute.aws.target","value":"fargate"}
{"type":"result","status":"success","files":["providers.tf"],"...":"..."}
```

- Each stdout line is flushed immediately. No ANSI, progress spinners, or prompts mixed in.
- Answer is validated by ID; invalid answer returns `{type:"error", id, code, message, hint}` without advancing.
- Questions are generated from the same catalog as the human interview.
- `capabilities` exposes the question catalog, option metadata, defaults, dependencies, and provider availability so agents can pre-plan or bypass the interview with `--spec`.

### 3.3 MCP server

`dodeploy mcp` is a thin synchronous stdio JSON-RPC 2.0 server over the same core handlers. No async runtime, no network listener.

Tools:

- `dodeploy_capabilities` — providers, options, limitations, schemas.
- `dodeploy_analyze` — compose path/content + provider.
- `dodeploy_generate` — compose path/content or IR spec; preview or write; returns structured result.
- `dodeploy_doctor` — environment checks.
- `dodeploy_interview_start` / `dodeploy_interview_answer` — stateful session for agents that need guided choices, returning the same explanatory question objects as NDJSON.

Resources:

- `dodeploy://agent-guide`
- `dodeploy://capabilities`
- `dodeploy://schema/ir`
- `dodeploy://docs/providers`

MCP contract tests run against real agent clients (at minimum the official MCP inspector + one stdio client). The server must not expose filesystem writes unless the tool call requests them and validation passes.

### 3.4 Explanatory interview catalog

Each question is a typed object shared by TTY, NDJSON, MCP, and docs:

- `id`: stable dotted ID (for example `storage.object.enabled`).
- `prompt`, `why`: what is asked and why it changes output.
- `details`: provider notes, cost tier, consequences, limitations, defaults.
- `options[]`: `value`, `label`, `description`, `details`, `costTier`, `available`, `unavailableReason`.
- `default`, `examples`, `validation`, `dependsOn`, `canGoBack`, `docsRef`.
- `effects`: IR fields/output files/diagnostics affected.

Interview flow improvements:

- Multi-service support, multiple datastores, volumes, ports, env/secrets, healthchecks, dependencies, target/region/sizing.
- Explain provider tradeoffs and show only implemented options; unavailable options show why.
- Review screen summarizes decisions, deferred work, estimated cost posture, and previews Terraform before writing.
- Allow back/change and safe cancel without partial writes.
- Human UI uses a Clack-style prompt library with help/detail panels; machine modes use the same question data.
- Add verbosity control so agents can ask for rich explanations without always paying full token cost.

## 4. Expanded options and capabilities

Higher-level options are only offered when they exist end-to-end: IR field, validation, provider rule/render, Terraform verification, interview copy, and capability entry. Unimplemented features appear as `unsupported`/`planned` with a reason, never as selectable choices.

Candidate expansion slices after parity (priority order):

1. Explicit compute target selection and defaults for every provider.
2. Region validation/defaults per provider; preserve explicit user values.
3. Sizing/resource limits, scaling, healthchecks, command/entrypoint.
4. Managed vs self-hosted datastore choices, versions, HA/backup/retention.
5. Public/private networking, TLS/domain, load balancer choice, service discovery.
6. Object vs block storage, persistent-volume limitations/deferred work.
7. Secrets/env handling and secret manager references.
8. Remote Terraform state backend, CI/CD output, observability.

Every slice requires a capability matrix update and golden + Terraform tests. Avoid adding flags that mutate behavior without corresponding renderer support.

## 5. Rust architecture

Single Cargo package, library + binary, one binary artifact:

```text
src/
  main.rs                 # thin args -> cli::run
  lib.rs
  cli.rs                  # clap definitions + shared dispatch
  capabilities.rs         # provider/target/option/diagnostic registry
  compose/                # YAML parse, normalize, ports, schema
  ir/                     # typed IR, validation, diagnostics
  rules/                  # shared rule engine
  providers/{aws,gcp,azure}/ # rules + renderers
  render/                 # deterministic HCL writer + atomic writes
  interview/              # catalog, validation, state machine
  drivers/                # tty, jsonl, scripted
  agent/                  # JSON contract helpers, preview, spec input
  mcp.rs                  # sync stdio JSON-RPC
  doctor.rs
  ui/                     # banner, TTY formatting
```

Core pipeline:

```text
input (compose | spec | interview)
  -> parse/normalize -> IR validate -> rules -> render -> preview | write -> result JSON
```

One function per step, shared by every command and protocol. No command-specific reimplementation of parsing, validation, rendering, or result shaping.

### Crate choices (verify in Phase 0 spike)

Keep dependencies small and synchronous:

- `clap` (derive, only used features) + `clap_complete` if completion generation is included.
- `serde`, `serde_json`.
- YAML parser: use `yaml_serde` (pure-Rust libyaml-rs based) after `serde_yaml_ng` pulled the unmaintained `unsafe-libyaml` advisory; verified anchors, merge keys, profiles, scalar typing, and duplicate-key behavior.
- `cliclack` or equivalent for TTY prompts; behind a normal module, no runtime cost in machine paths.
- `thiserror` for typed internal errors; convert only at command boundary.
- `schemars` if schemas are derived; otherwise static schema files with tests. Prefer derive to prevent drift if compile costs are acceptable.
- Dev only: `tempfile`, process helpers; avoid heavyweight test frameworks.

Reject unless proven necessary: `tokio`, `rmcp`/async SDK, `reqwest`, databases, templating engines, `miette` for JSON-mode output.

Build profile: release `opt-level = 3`, thin/fat LTO, one codegen unit where build time permits, `strip = true`. Benchmark and record before tuning further.

### Performance budgets

- `dodeploy --version` p95 <= 10 ms on dev laptop (current Node ~50 ms).
- Analyze/generate small fixture <= 15 ms p95 excluding filesystem variance.
- Small-fixture peak RSS <= 20 MB.
- Stripped macOS/Linux binary <= 8 MB target.
- One read, one parse, one render/write pass; no repeated file reads; no unnecessary clones.
- Bench script with fixture matrix + optional CI smoke check; track results in docs, avoid noisy hard failure thresholds.

### Lean-code rules

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `#![deny(warnings)]` where practical; enable dead-code/unused lints.
- No unused functions, flags, crates, or duplicated handlers.
- Prefer direct structs/enums over trait objects/registries unless multiple providers require them.
- Delete TS code only at cutover; no parallel feature implementation in both languages after Rust feature lands except the parity oracle during migration.

## 6. Migration workflow

Keep the TypeScript CLI as an oracle during the port. No big-bang replacement.

| Phase | Work | Exit gate |
|---|---|---|
| 0. Freeze contracts | Publish v1 JSON/IR/schema contract; build golden corpus from reviewed TS outputs; define intentional deltas (`doctor` runtime, help/banner, version); add parity runner. | Corpus reviewed; golden compare script works against TS. |
| 1. Rust skeleton | Cargo package, CLI shell, version/help, `capabilities` skeleton, release profile, bench harness. | Binary builds; `--version` perf budget met; smoke tests pass. |
| 2. Core parity | Port compose parse/normalize/IR, ports, diagnostics, rules engine. | Unit + golden parity for all parse/IR/rules fixtures. |
| 3. Provider parity | Port AWS/GCP/Azure rules and HCL renderers, write/preview behavior. | Generated files byte-identical on corpus; strict Terraform matrix passes on Rust output. |
| 4. CLI parity | `analyze`, `generate`, `doctor`, flags, JSON envelopes, error codes, dry-run/force. | CLI golden + exit-code parity; PTY behavior reviewed. |
| 5. Agent surface | `--spec`, `--preview`, `capabilities`, `schema`, NDJSON interview protocol, `mcp`, verbosity/explain. | Protocol schema tests, MCP contract tests, agent guide examples tested. |
| 6. Interview + options | Catalog-driven explanatory interview; expanded options as vertical slices with capability gating. | Question catalog tests; JSONL/TTY/MCP parity; new option Terraform tests. |
| 7. Distribution | Release matrix, checksums/signing, curl installer, Homebrew tap, npm wrapper, docs. | Fresh macOS/Linux install tests pass via brew, curl, npm, cargo. |
| 8. Cutover | Remove TS oracle, simplify CI, archive old docs/plan, release 0.5. | All golden/CI/Terraform/install/docs checks green; no Node requirement. |

PRs should be small and phase-scoped. Keep existing TS CI while migration runs; add Rust fmt/clippy/test/build/golden jobs. Parity job builds both CLIs and diffs outputs. Terraform verification runs against Rust output once Phase 3 begins.

### Parity scope

Exact byte parity required for:

- Compose parsing, normalization, IR semantics, diagnostics, recommendations.
- Generated Terraform files and file sets.
- `analyze`/`generate` JSON envelopes (except documented additive fields).
- Error categories/exit codes for shared cases.

Reviewed intentional differences:

- `doctor` reports Rust binary/runtime instead of Node; schema version and check ID documented.
- Rust-owned help, banner, version, completions.
- New agent-only fields/commands.

Golden corpus lives in `tests/golden/` and is shared by TS/Rust runners. Every fixture records input, args, expected stdout/stderr/exit, output directory tree, and normalized diagnostics. Updating goldens requires explicit review; never auto-bless in CI.

### Testing pyramid

1. Unit tests per module.
2. Golden parity tests (primary contract).
3. Existing scenario catalog semantic tests and strict Terraform provider matrix.
4. CLI integration: stdout/stderr separation, exit codes, `--json`, `--preview`, collisions, non-TTY behavior.
5. Protocol tests: NDJSON transcript, MCP initialize/list/call/error, JSON schemas.
6. Human PTY tests (or minimal scripted equivalent) for TTY interview and cancellation.
7. Installer/release tests: checksum verification, install path, PATH instructions, brew formula.
8. Performance benchmark script (startup, generation, RSS, binary size).

### Risks and mitigations

- **YAML semantics drift:** spike parser before locking goldens; include anchors, merge keys, profiles, invalid shapes, scalar/env edge cases.
- **Golden tests enshrine bugs:** review baseline before freezing; keep semantic assertions alongside snapshots.
- **Scope creep from more options:** capability-gated vertical slices only; parity gate first.
- **Agent prompt/token bloat:** verbosity levels + concise protocol; test token size on fixture interviews.
- **MCP protocol mismatch:** use official spec test/inspector; keep JSON-RPC server minimal and well-tested.
- **Packaging/signing friction:** start release matrix early; test clean-machine curl and brew installs; document notarization/codesign requirements.
- **Over-engineering Rust:** lint dead code, single pipeline, avoid async/HTTP/extra crates unless measured need.

## 7. CI and CD jobs

Keep `.github/workflows/ci.yml` as the required PR/push gate and replace `release.yml` with a tag-driven release workflow. Existing TS jobs remain until cutover; Rust jobs become required as each phase lands. Use minimal `permissions`, pinned action SHAs, concurrency cancellation, and no long-lived cloud credentials.

### CI jobs (bugs, lint, security)

| Job | Checks |
|---|---|
| `lint` | `cargo fmt --check`; `cargo clippy --all-targets --all-features -- -D warnings`; `cargo check --locked` on pinned MSRV/toolchain; no unused/dead code |
| `test` | `cargo test --locked`; golden parity (TS vs Rust during migration); CLI stdout/stderr, exit codes, JSON violation tests; NDJSON protocol tests; MCP contract tests; PTY/interview tests; no skipped tests |
| `coverage` | `cargo llvm-cov` line/branch report and threshold; fail on uncovered new paths or lowered baseline |
| `terraform` | Strict AWS/GCP/Azure matrix with Terraform 1.9.8; all generated filesets validated/mock-planned; any missing tool or skip fails |
| `security-deps` | `cargo deny check` (advisories, bans, licenses, sources) + `cargo audit`/OSV scan; dependency review on PRs; lockfile committed and `--locked` everywhere |
| `security-scan` | Secret scan (gitleaks or equivalent); SAST/CodeQL for Rust where supported; security-focused Clippy lints; workflow audit (`zizmor` if adopted); forbid unsafe without documented review |
| `supply-chain` | Manual pinned dependency review (no automated update bot); license/SBOM checks; confirm release assets built in CI only |
| `fuzz` | Scheduled/nightly `cargo fuzz` or proptest suite for compose/YAML parser and spec validation; not on every PR unless fast |
| `installer-lint` | `shellcheck` + `sh -n` on `install.sh`; checksum-path tests; smoke install/run in clean Linux container |
| `perf` | Benchmark script comparing startup/generation/RSS/binary size against recorded budgets; informational unless regression exceeds tolerance |

Branch protection requires the lint, test, Terraform, and security jobs. Security checks must run on `pull_request` and `main`, not only releases. Dependency updates are manual and pinned to avoid unexpected release churn; security scans still gate merges.

### CD jobs (release only)

Trigger: signed/tagged release (`v*`) after CI passes, or manual release-candidate dispatch.

1. **Build matrix:** release profile for macOS arm64/x86_64 and Linux x86_64/aarch64; `--locked`; validate each binary (`--version`, `--help`, smoke fixture).
2. **Sign and attest:** generate `SHA256SUMS`; sign checksums/assets (cosign or minisign); macOS codesign/notarize; attach GitHub artifact provenance/SBOM where supported. Never upload unsigned binaries as default install candidates.
3. **Publish GitHub Release:** upload archives, checksums, signatures, generated release notes.
4. **Publish Homebrew tap:** update formula version, URLs, and checksums in `archbaer/tap`; run `brew install` + `dodeploy --version` in a macOS job before marking release complete.
5. **Publish npm wrapper:** publish platform binary packages and main wrapper with `--provenance`; smoke test `npx @archbaer/dodeploy --version` on Linux and macOS.
6. **Verify curl installer:** fresh Linux/macOS runner runs `curl ... | sh` into a clean HOME, verifies checksum handling and binary execution; test a corrupted download is rejected.
7. **Release protections:** keep release secrets in protected GitHub environments; use OIDC for npm provenance/GitHub auth where possible; no cloud deploy step because DoDeploy only distributes a local CLI. Rollback by deprecating the bad npm version and repointing Homebrew/installer to the prior release.

## 8. Distribution and installation

Release assets (first wave): macOS arm64/x86_64, Linux x86_64/aarch64 (prefer static musl where practical). Windows deferred until requested. Each asset named by version/target with SHA-256 checksum; optional signing/notarization for macOS.

Channels:

1. **curl installer:** `curl -fsSL <repo>/install.sh | sh`
   - POSIX sh, detects OS/arch, downloads pinned/latest release, verifies checksum, installs to `~/.local/bin/dodeploy` by default.
   - Supports `--version`, `--dir`, `--no-modify-path`; never sudo by default; prints PATH instruction if needed.
   - Shell completions generated by `dodeploy completions <shell>`.
2. **Homebrew:** `archbaer/tap` formula `dodeploy`, updated by release automation with asset URLs + checksums. `brew install archbaer/tap/dodeploy`.
3. **npm compatibility wrapper:** keep `@archbaer/dodeploy` package; JS shim resolves per-platform `optionalDependencies` package containing the native binary, then execs it. `npx @archbaer/dodeploy` unchanged. Direct binary remains fastest path.
4. **cargo install** for Rust users/devs (optional).

Release workflow: tag/release after CI, build matrix, tests, upload assets/checksums, update Homebrew tap, publish npm wrapper, create GitHub Release notes. Keep existing npm package name; version bump documented at cutover.

## 9. Documentation

Match the `tennisConnect` structure: concise README with diagrams, decisions, status, and detailed docs links.

- `README.md` — what it does, install (brew/curl/npx), quick start, pipeline diagram, agent usage, command summary, status, docs links.
- `docs/install.md` — all install methods, PATH troubleshooting, completions, uninstall, signing notes.
- `docs/cli-reference.md` — commands, flags, exit codes, stdout/stderr, examples.
- `docs/agent-guide.md` — LLM-first: canonical calls, JSON/NDJSON protocol, MCP setup/tools, schemas, recipes, verbosity/token guidance, limitations.
- `docs/interview.md` — question catalog rationale, provider/cost explanations, how to answer non-interactively.
- `docs/providers.md` — AWS/GCP/Azure matrix, targets, cost tiers, unsupported features.
- `docs/generated-terraform.md` — output files, edit/review workflow, deferred TODO semantics.
- `docs/architecture.md` — modules, pipeline, capability registry, single-source design.
- `docs/testing.md` — golden norm, parity run, Terraform matrix, how to update goldens.
- `docs/local-development.md` — Rust toolchain, build, test, benchmark, cross targets.
- `docs/security.md` — local-only model, secret redaction, write safety.
- `docs/release.md` / `docs/ci.md` — release matrix, Homebrew/curl/npm pipeline, required checks.
- `AGENTS.md`/`llms.txt` pointer for agent tooling and generated/checked CLI help snippets.

Docs examples are tested or generated from real CLI/schema output where practical.

## 10. Open decisions before coding

1. Rust MSRV/toolchain pin and whether Windows is deferred.
2. Version cutover decided: `0.5.0` (not `1.0.0`); `schemaVersion` remains `1.0`.
3. Whether npm wrapper remains supported long-term or is deprecated after curl/brew adoption.
4. MCP tool naming/stability and whether interview sessions live in MCP or only in CLI JSONL.
5. First expanded-option slice priority (sizing vs networking vs storage).
6. Signing/notarization credentials and whether releases use cargo-dist or a custom workflow.
7. Final list of intentional parity exceptions before freezing goldens.
