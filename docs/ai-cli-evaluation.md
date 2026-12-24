# DoDeploy CLI, Interview, and Terraform Verification Plan

**Status:** Historical design note from the retired TypeScript implementation (updated 2026-10-10). The TypeScript CLI, its tests, and `src/` paths were removed in the Rust 0.5.0 cutover; current implementation is `rust/`. `scripts/eval-ai-cli.mjs` now invokes the Rust binary and remains an unwired manual helper.

> **For implementation:** Follow the tasks in order using the executing-plans skill. Check off steps only after their acceptance checks pass. Do not commit this document or other changes without a later instruction authorizing commits.

**Goal:** Make Compose conversion and the default no-file interview produce verifiable Terraform, establish comprehensive regression coverage, and measure whether LLMs benefit from using DoDeploy.

**Architecture:** Reuse the existing Compose parser, project IR, interview driver, provider rules, and renderers. Drive them from a shared scenario catalog, then validate every successful generated fileset with Terraform in a required CI job. Add structured CLI results and a richer adaptive interview before deciding whether an MCP adapter is justified.

**Tech stack:** Node.js >=22.12, TypeScript, Commander, Clack, Zod, Vitest, existing provider renderers, GitHub Actions, Terraform CLI. Python 3 standard-library PTY support is proposed for actual terminal interaction tests, avoiding a native Node PTY dependency.

**Spec:** The requirements, interface decisions, scenario matrices, and acceptance criteria in this document implement the user's 2026-10-10 request.

## 1. Requirements and constraints

- Keep this plan uncommitted. The requested work now is planning and exploratory CLI probes.
- Cover standard Compose files at several complexity levels, unusual valid inputs, invalid inputs, and unsupported features.
- `dodeploy generate` with no file defaults to an interview when stdin is a terminal. This already happens; preserve it.
- Keep `--no-interview` for automation. A no-file, non-interactive request must fail with an actionable explanation.
- Preserve the existing bare `dodeploy` help behavior; the default-interview requirement applies to `generate`.
- Make interview choices depend on requirements and provider capabilities, rather than simply offering every target in a budget-dependent order.
- Let a no-file interview describe multiple services with different roles and multiple datastores, including PostgreSQL plus Redis.
- Compare equivalent Compose and interview inputs at the IR and Terraform configuration levels.
- Local checks must remain useful when Terraform is absent. Report exactly which validation layers ran.
- Required CI Terraform checks must fail if Terraform is missing, installation fails, a provider cannot initialize, a case is skipped, or validation fails.
- Install Terraform CLI, which understands HCL and provider schemas. There is no separate “Terraform HCL” executable to install.
- Use synthetic images and secrets. Ordinary PR CI must not require cloud credentials or provision cloud resources.
- Test the supported deployment subset. Unsupported requirements must be diagnosed explicitly and must not be counted as deployed.
- Preserve exact npm dependency versions and current Node version checks.
- Do not claim numerical AI usability, preference, or token savings until actual model runs support them.

## 2. What exists today, and observed gaps

### Repository evidence

| Existing component | Current behavior | Planned change |
|---|---|---|
| `src/cli.ts` | Human text output; no-file generation interviews by default; non-TTY interview fails fast | Add a structured result contract and maintain explicit terminal behavior |
| `src/interview/interview.ts` | Provider/budget/region; one workload and role for all new services; AWS target per service; at most one new datastore; object storage choices | Collect requirements per service, repeat datastore selection, filter targets by capabilities |
| `src/interview/driver.ts` | Scripted answers return unchecked values and do not record offered options | Record prompts and validate test answers against offered options |
| `src/ir/schema.ts` | Region defaults to `us-east-1` for every provider | Use provider-appropriate defaults in generation/interview; retain explicitly chosen regions |
| `src/generate.ts` | Renderer diagnostics are collected, then writing proceeds; successful output can contain deferred work | Treat fatal render diagnostics as failure before writing; distinguish deferred success |
| `src/render/write.ts` | Writes directly and can overwrite files or leave partial output | Refuse collisions by default; preflight writes and test failures |
| `tests/render/terraform-validate.test.ts` | Small IR-based matrix; entire suite skips when Terraform is missing | Expand and make strict CI runs fail rather than skip |
| `tests/render/semantic-terraform.test.ts` | Useful Compose semantics tests; Terraform calls are conditional | Separate always-on semantic checks from explicit Terraform integration checks |
| `.github/workflows/ci.yml` | Already installs Terraform 1.9.8 before coverage tests | Add an independently visible, mandatory provider matrix and execution accounting |
| `scripts/eval-ai-cli.mjs` | Manual Rust-CLI smoke helper: one Compose fixture, three providers, timings and counts; not wired into npm scripts/CI | Keep as optional smoke entry point; report assertions and validation status, not just exit codes |

AWS EC2-box and App Runner renderers already exist and can add `ec2.tf` and
`apprunner.tf`. Tests must not assume every output contains exactly six files.
Stateful VM/ASG rendering remains a different, deferred path. Do not confuse an
implemented EC2-box target with complete stateful VM support.

### CLI probes performed on 2026-10-10

These probes used the actual CLI in a PTY, not only the ScriptedDriver.

1. **AWS no-file web + PostgreSQL**
   - Command: `rust/target/release/dodeploy generate --name eval-web --provider aws --budget production --out <temporary-directory>`.
   - Answers: `us-east-1`, containers, service `api`, web, ECS Fargate, database yes, PostgreSQL, object storage no.
   - Exit 0; six files; ECS service and RDS instance present.
   - The interview asked for neither an image nor ports. Output used `var.api_image`; there was no ALB listener or service-to-database ingress rule.
   - Compared with CLI output for `web-db-redis.yaml`: Compose generation included image, port 8080, ALB listener, PostgreSQL, Redis, and dependency networking.
   - Reproducing that Compose stack is currently impossible through the no-file interview: no second datastore, port, or dependency questions exist.

2. **GCP no-file worker + both object storage kinds**
   - Command: `rust/target/release/dodeploy generate --name eval-gcp-worker --budget balanced --out <temporary-directory>`.
   - Answers: Google Cloud, `europe-west1`, containers, service `worker`, worker, database no, storage yes, both.
   - Provider prompt worked, but region initially displayed AWS's `us-east-1`; the probe replaced it.
   - Exit 0; a Cloud Run job and two storage buckets were generated; image remained deferred.
   - Object storage is an interview-specific input today. Named Compose volumes are persistent mounts, so they are not an equivalent object storage input.

Terraform is absent locally. These probes establish command behavior and inspectable
output differences; they do not establish provider-schema validity or deployment readiness.
The earlier one-fixture timings remain smoke data, not an LLM evaluation.
Remove the prior subjective 6.5/10 and preference scores from the evidence baseline.

## 3. Revised priority and delivery order

| Order | Deliverable | Reason | Completion evidence |
|---:|---|---|---|
| 1 | Scenario catalog, semantic assertions, and strict Terraform CI | Establish correctness and eliminate silent validation gaps | Expected/executed counts match; zero skipped Terraform cases |
| 2 | Structured results and `--json` together | Agents need predictable success, deferred work, and failure data | JSON contract tests for all three commands |
| 3 | Adaptive interview and Compose parity | No-file mode must express realistic applications and narrow choices | Scripted and PTY paths agree with corresponding Compose outputs |
| 4 | Output collision protection, then simple preview | Make file generation predictable and reviewable | Existing files survive rejected writes; preview writes nothing |
| 5 | Controlled LLM experiments | Replace judgment scores with measured task outcomes | Paired correctness, latency, token, and repair reports |
| 6 | MCP only for identified clients | Useful for clients without shell access; reuse stable APIs | CLI/MCP parity and measured client demand |

Build correctness tests before treating speed, transport, or file count as evidence of usefulness.

## 4. Shared scenario catalog and test layers

Create `tests/scenarios/catalog.ts` as the single list of scenario IDs, fixtures,
provider applicability, expected outcome, required assertions, expected deferred
items, and optional interview recipe. Use existing fixtures where they already
describe a scenario; add new files under `tests/compose/fixtures/` and
`tests/compose/fixtures/edge/`.

Each scenario entry must specify:

- Stable ID and complexity level.
- Compose fixture path, providers, and budget where relevant.
- Expected outcome: fatal input error, supported generation, or explicitly deferred generation.
- Expected normalized compute, datastores, storage, ports, and dependency edges.
- Required and forbidden resource families for each provider.
- Required diagnostic codes/deferred items; secret-value sentinels that must never appear.
- Exact expected generated file set, including optional AWS files.
- Whether an equivalent no-file interview is possible and its answer recipe.
- Which layers execute; a negative-input case is not a skipped Terraform case.

### Validation layers

| Layer | Runs locally without Terraform? | Measures |
|---|---|---|
| Parse/normalize | Yes | YAML/Compose validation, classification, resources, dependencies, diagnostics |
| Interview logic | Yes | Offered choices, narrowing, collected IR, invalid input and cancellation |
| Render semantics | Yes | Known resource wiring, value escaping, declared variables, omissions and secret redaction |
| Actual CLI/PTY | Yes, after build and with Python 3 | Prompts, keyboard choices, exit codes, writes, timeout/cancellation |
| Terraform formatting/schema | No; mandatory in CI | HCL formatting, installed provider schema validity, internal references |
| Terraform mock plan | No; mandatory in CI | Configuration assertions with mocked providers and no cloud API calls |
| LLM experiments | Separate, explicitly configured run | End-to-end task correctness, model choices, tokens, time, repairs |

The local semantic layer extends existing focused tests; do not invent an incomplete
HCL parser and present it as Terraform validation.

### Standard Compose suite

Use explicit image tags, project names, published/container ports, and dependency
names in each fixture. Most scenarios run against all three providers.

| ID | Level / fixture | Setup | Required checks |
|---|---|---|---|
| C01 | Minimal / `single-web.yaml` | Nginx, `8080:80` | Image/port preserved; correct public compute resource and endpoint |
| C02 | Minimal / `single-worker.yaml` | Portless background container | No public ingress; provider mapping and continuous-worker limitations explicit |
| C03 | Common / `web-postgres.yaml` | API + PostgreSQL 16, dependency | One relational DB; version mapping; dependency wiring or named deferred networking |
| C04 | Common / `web-mysql.yaml` | Web + MySQL 8.0 | MySQL resource and matching outputs; no accidental PostgreSQL resource |
| C05 | Common / existing `web-db-redis.yaml` | API + PostgreSQL + Redis | Both datastores; preserved resource limits; no secret URL values in HCL |
| C06 | Common / `frontend-api-db.yaml` | Frontend + API + PostgreSQL + Redis | Mixed dependencies; service identity preserved; no unsupported routing silently emitted |
| C07 | Common / `api-worker-db-cache.yaml` | Public API + private worker + DB + Redis | Roles differ; worker has no ALB/ingress; both clients have required dependencies |
| C08 | Common / existing `multi-web.yaml` | Two web services with distinct host ports | Both routes/outputs; no orphan target groups; provider port limits diagnosed |
| C09 | Storage / `single-volume.yaml` | One app using a declared named volume | Named persistent mount deferred explicitly; no unattached storage resource |
| C10 | Storage / existing `stateful-volume.yaml` | Multiple consumers of one volume | Consumer set preserved; exactly named deferred storage work |
| C11 | Network / existing `multi-network.yaml` | Front and back networks; private DB | Attachments recognized; unsupported network isolation diagnosed instead of implied |
| C12 | Build / existing `build-only.yaml` | Dockerfile build, no pushed image | Image variable declared and referenced; build/push deferred |
| C13 | Build / `build-and-image.yaml` | Build context plus pushed image | Correct image precedence; no unnecessary missing-image variable |
| C14 | Runtime / `runtime-options.yaml` | Commands, entrypoint, healthcheck, limits, public and secret env | Argument order, sizing adjustment diagnostics, secret omission, provider-specific unsupported settings |
| C15 | Compose reuse / `anchors-profiles.yaml` | YAML anchors/merges, default and profiled services | Merge resolved; default services included; ignored profiles reported |
| C16 | Data / `multiple-datastores.yaml` | PostgreSQL + MySQL + Redis | Distinct resources/labels and outputs; no engine substitution |
| C17 | Data / `mongodb.yaml` | Web + MongoDB | Actual provider behavior verified; unsupported mappings deferred without false success |
| C18 | Real application / `wordpress-mysql.yaml` | WordPress + MySQL + persistent uploads | Standard stack classified; persistence gap and credentials identified |
| C19 | Job / `one-shot-job.yaml` | Portless finite command | Commands preserved; job/background mapping matches declared contract |
| C20 | Larger application / `multi-service.yaml` | 10 compute services, mixed roles, DB, cache, shared volume | Every service accounted for; unique labels and routes; stable output across reruns |

Initial baseline: **20 standard scenarios × 3 providers = 60 generation cases**.
All successfully generated outputs must undergo Terraform validation, including
outputs containing deliberate TODOs. Invalid-input cases are accounted for separately.

Do not assert that a Cloud Run job is equivalent to a continuously running Compose
worker. Add a named limitation when a selected mapping changes lifetime or scheduling.
Likewise, provider-schema validity must not imply preserved Compose network isolation.

### Concrete Compose test seeds

Use the following as initial fixtures, with expectations in the catalog. They are
synthetic test inputs; image references do not need to be pulled during generation.

**C01: minimal published web container**

~~~yaml
name: l1-web
services:
  web:
    image: nginx:1.27-alpine
    ports:
      - "8080:80"
~~~

The interview recipe supplies the same project name, image, container port 80,
published port 8080, and public HTTP intent. AWS parity explicitly selects Fargate
on both paths. Assert one web unit and one public route, not merely a compute file.

**C03: conventional API plus relational database**

~~~yaml
name: l2-api
services:
  api:
    image: ghcr.io/example/api:1.0.0
    ports:
      - "8080:8080"
    environment:
      DATABASE_URL: postgres://db:5432/app
      LOG_LEVEL: info
    depends_on:
      - db
  db:
    image: postgres:16-alpine
    environment:
      POSTGRES_PASSWORD: TEST_ONLY_PASSWORD_SENTINEL
~~~

Assert API image/port, datastore name `db`, engine PostgreSQL, version 16,
and the API-to-DB dependency. The literal connection URL is secret-like under the
current heuristic: test omission plus a named injection requirement, rather than
expecting that Compose's hostname becomes a working cloud connection automatically.

**C07: API, worker, database, cache, and persistent uploads**

~~~yaml
name: l3-application
x-runtime: &runtime
  image: ghcr.io/example/app:2.0.0
  environment:
    LOG_LEVEL: info
    DATABASE_URL: postgres://db:5432/app
    REDIS_URL: redis://cache:6379
services:
  api:
    <<: *runtime
    ports:
      - "8080:8080"
    depends_on:
      db:
        condition: service_healthy
      cache:
        condition: service_started
    volumes:
      - uploads:/app/uploads
    networks:
      - frontend
      - backend
    deploy:
      resources:
        limits:
          cpus: "0.5"
          memory: 1G
    healthcheck:
      test: ["CMD", "curl", "-f", "http://localhost:8080/health"]
      interval: 30s
      timeout: 5s
      retries: 3
  worker:
    <<: *runtime
    command: ["node", "worker.js"]
    depends_on:
      - db
      - cache
    volumes:
      - uploads:/app/uploads
    networks:
      - backend
  db:
    image: postgres:16-alpine
    environment:
      POSTGRES_PASSWORD: TEST_ONLY_PASSWORD_SENTINEL
    networks:
      - backend
  cache:
    image: redis:7-alpine
    networks:
      - backend
volumes:
  uploads: {}
networks:
  frontend: {}
  backend:
    internal: true
~~~

Assert distinct public API and private worker roles, both datastore dependencies,
the shared-volume consumer set, normalized limits, and preserved worker arguments.
Verify explicit diagnostics for unsupported persistent mounts and network isolation;
do not treat network-name recognition as enforcement of `internal: true`.

**C12: image not yet built or pushed**

~~~yaml
name: l1-build
services:
  api:
    build:
      context: ./api
      dockerfile: Dockerfile
    ports:
      - "8080:3000"
~~~

Generation must not run Docker or claim the image exists. Both input paths declare
the same required image variable and deferred build/push requirement. Mock-plan
tests supply a synthetic image value so schema/configuration assertions can run.


### Edge and negative suite

Each row represents a focused fixture or parameterized variant. Keep a single cause
per negative case so the expected diagnostic remains unambiguous.

| ID | Input / condition | Expected behavior |
|---|---|---|
| E01 | Malformed YAML and duplicate YAML keys | Fatal parse diagnostic; no generated files |
| E02 | Missing/empty `services`; service without image or build | Fatal shape diagnostic; service path identified |
| E03 | Numeric/string/long-syntax ports; container-only exposure | Correct normalized port values; no fabricated public route |
| E04 | IPv4 loopback, IPv6 loopback, wildcard host binds | Loopback remains private; unsupported IPv6 form gets a named diagnostic |
| E05 | Ports 0/65536, malformed strings, unsupported protocol | Invalid ports rejected or explicitly omitted under documented policy; no invalid HCL |
| E06 | Port ranges and multiple routes per service | Named unsupported-range/route-limit diagnostics; no orphan resources |
| E07 | Two services sharing one published host port | AWS ambiguity diagnosed; no duplicate listener or unused target group |
| E08 | UDP-only and mixed TCP/UDP exposure | Supported TCP preserved; unsupported public UDP diagnosed per provider |
| E09 | Repeated identical port mappings | Deduplicated task mappings; intentional distinct listeners retained |
| E10 | Environment map/list; number, boolean, null, `KEY=`, bare key, values containing `=` | Documented normalization; no dropped nonsecret value |
| E11 | Quotes, backslashes, newlines, dollar/percent interpolation tokens in values | Safe HCL literal escaping; no accidental Terraform expression evaluation |
| E12 | Password/token/connection URL sentinels | Secret names diagnosed; values absent from HCL, JSON, and CLI logs |
| E13 | CPU zero/negative/NaN; malformed/zero memory; unsupported provider sizing pair | Invalid limits rejected; supported adjustment diagnosed with exact effective values |
| E14 | Healthcheck string/list/disabled; invalid interval/timeout/retries | Defaults or rejection follow documented contract; no claimed preserved unsupported probe |
| E15 | Same sanitized label from distinct names; name sanitizing to empty | Fatal render/name diagnostic before writes |
| E16 | Command/entrypoint string, array, empty array, quotes | Preserve configured semantics; provider limitations explicit |
| E17 | Bind, anonymous, undeclared named, long-form and read-only volumes | No misclassified object storage; unsupported mounts identified by service/name |
| E18 | Array/map `depends_on`, missing target and dependency cycle | Known edges preserved; missing dependencies diagnosed; no cyclic Terraform references |
| E19 | All services behind profiles | Report zero active services explicitly; do not call empty deployment complete |
| E20 | Unresolved Compose interpolation; `env_file`, top-level secrets/configs | Do not silently invent values or ignore credentials; explicit unsupported-input diagnostics |
| E21 | Database distro tags, patch tags, latest, unknown tag, MariaDB | Correct version policy; unknown defaults and MariaDB/MySQL compatibility caveat explicit |
| E22 | DB-only stack and no-compute output | Valid declared variables/outputs; no stray compute/ingress references |
| E23 | Unreadable input, output path is a file, unwritable directory, partial write failure | Nonzero status with stage; no misleading “Written” success |
| E24 | Existing generated file, unrelated file, directory/file collision, stale optional AWS file | Collision contract enforced; unrelated content preserved; stale target artifacts never silently retained |

Run applicable successful edge variants through Terraform for every relevant provider.
Run invalid variants through CLI and API; require nonzero result and no output writes.
A manifest must enumerate the expanded cases so test counts do not rely on table row counts.

Add harness failure tests: broken HCL; unsupported provider attribute; undeclared
reference; incorrect ingress assertion; missing Terraform under strict mode; provider
initialization failure; subprocess timeout; invalid validation JSON. Each must make
the strict suite fail. This proves the gate catches errors rather than merely running commands.

## 5. Adaptive default interview design

### Entry and progress

- No file + TTY: start provider/budget/region interview automatically.
- Provider or budget passed as a flag: omit that question.
- No file + non-TTY: explain that interactive input requires a terminal; do not hang.
- File + interview: preserve parsed information; ask only about unknown or revisable requirements.
- Invalid answers: explain the constraint and repeat that question; do not reach a broken IR.
- Before writing: show a summary of services, selected targets, databases, ingress, and deferred items; allow confirm/cancel.
- Cancellation at any stage: exit 130 and write no files.
- Keep advanced questions behind an explicit “configure advanced settings” choice.
- Do not add a new interactive flag or response-file format just to automate tests. Use the existing driver seam and real PTY tests.

### Questions and narrowing rules

| Stage | Options / collected values | How later choices narrow |
|---|---|---|
| Deployment | AWS/GCP/Azure; cheapest/balanced/production; region | Provider chooses region default and available targets; budget ranks eligible targets |
| Service creation | Add service repeatedly; unique name; web/worker/one-shot job/stateful | Each service gets its own role; no single role applied to every name |
| Image | Pushed image URI, build context, unknown image | Unknown/build-only becomes a named deferred image input; registry compatibility affects target choices |
| Connectivity | Public HTTP, internal-only, TCP/UDP; container/published port | Only ask port when role/intent needs one; unsupported protocols exclude incompatible targets |
| State/persistence | Stateless or persistent; volume name and consumers | Incompatible managed targets excluded; unavailable persistent mappings shown as deferred choices |
| Runtime | Optional CPU/memory, command, entrypoint, healthcheck, ordinary env and secret names | Validate values; disclose provider limitations; no collection of literal secret values |
| Datastores | Repeated name/engine/version; PostgreSQL, MySQL, Redis, MongoDB; managed/existing | Permit SQL plus cache; unsupported managed engines excluded or explicitly deferred |
| Dependencies | Select already named services/datastores; finalize once names exist | Build the same network dependency edges as Compose; reject unknown references |
| Storage | None/static assets/uploads/both; persistent mounts separately | Object storage and persistent volumes remain distinct; provider-specific implementation gaps visible |
| Target | Eligible provider target(s) with rationale, cost tier, and limitations | Capability filtering happens first; budget only orders compatible choices |
| Review | Confirm or cancel final configuration | No filesystem writes until confirmation and validation finish |

Provider-appropriate defaults proposed: AWS `us-east-1`, GCP `us-central1`,
Azure `eastus`. Test defaults separately from explicit region values. Do not
hardcode a claim that these are cheapest regions or query cloud APIs during interview.

### Capability examples that tests must pin

- AWS stateless public HTTP service can consider Fargate or App Runner; EC2-box is available for an explicitly accepted single-VM deployment.
- AWS worker does not offer App Runner. Unsupported protocols and incompatible entrypoints must not be silently discarded by target selection.
- App Runner registry restrictions must be surfaced; an arbitrary GHCR image is not automatically an eligible deployable image for that target.
- Stateful workload choice is visibly deferred where the renderer lacks stateful support; do not describe it as a ready VM deployment.
- GCP/Azure must not display AWS targets. Public UDP cannot silently become HTTP ingress.
- Cheapest budget does not override requirements or guarantee lowest cost; production budget does not imply HA that the renderer does not create.
- Existing/external datastore choice collects a connection requirement/reference and emits no managed datastore resource.
- Multiple datastore names must be unique within the relevant label namespace.
- If nothing is eligible, return a clear unsupported/deferred path or let the user revise requirements. Never force an incompatible recommendation.
- Use a shared pure eligibility function for interview and future agent interfaces; do not maintain separate MCP target logic.

### Interview test matrix

| ID | Journey | Assertions |
|---|---|---|
| I01 | No-file invocation with default prompts | Provider/budget/region asked; no supplied-flag questions repeated |
| I02 | Supplied provider and budget | First remaining question is region; proper default for provider |
| I03 | Public web, no DB/storage | Image and port asked; correct ingress; no unnecessary datastore questions |
| I04 | Private worker | No public port or load-balancer question; App Runner absent |
| I05 | Web + PostgreSQL + Redis | Two distinct datastore records; correct dependency edges |
| I06 | Frontend + API + worker | Per-service roles and images differ correctly |
| I07 | PostgreSQL versus MySQL versus MongoDB versus Redis | Appropriate engine/version choices and deferred mappings |
| I08 | Managed datastore declined / existing datastore chosen | No managed resource; external connection work remains explicit |
| I09 | Static assets, uploads, both, none | Correct object storage nodes; no persistent mount substitution |
| I10 | Persistent requirement | Target filtering and exact named deferred work |
| I11 | Every budget across every provider | All nine combinations; only eligible choices; no HA claims from budget alone |
| I12 | Duplicate/blank names; invalid port/limits; malformed image | Repeat invalid question; valid corrected answer accepted |
| I13 | Cancel at text/select/confirm/final review; stdin closes | Exit 130 or documented EOF failure; no write |
| I14 | Compose-assisted interview retains/declines DBs, ingress, and volumes | Parsed values preserved unless explicitly changed; network IR recomputed after edits |
| I15 | Build-only/unknown image | Deferred image variable; no false deployment-complete status |
| I16 | No eligible target | Explain exact incompatibility and permit correction/cancel |

Test every offered enum option with the scripted driver and every narrowing rule
with assertion of the offered option set. Test all datastore engines and storage
choices, not only successful default answers. Test prompt count and skipped branches.

### Compose/interview parity

Create parity recipes for C01, C03, C04, C05, C07, C08, C12, and C14.
Run each against all providers: **8 scenarios × 3 providers = 24 paired journeys**.
This produces 48 filesets; validate both sides.

Use the same name, region, budget, image, ports, dependency choices, and target on
both sides. When a Compose file cannot express a target choice, use its interview
path with the same target selection; do not compare Fargate with EC2 and call it parity.

- Compare normalized IR after removing only `meta.source`, per-node `source`, and datastore `detected`.
- Sort unordered maps and node collections by stable keys; preserve command and entrypoint argument order.
- Keep effective ports, versions, sizing, dependencies, secrets, storage consumers, and target choices in the comparison.
- Recompute network data through one shared helper after interview changes. Declining ingress/DBs must not leave stale rules.
- Compare recommendation rule IDs and deferred requirement sets, not incidental prose ordering.
- Format both Terraform outputs with the same Terraform version in comparison copies, then compare configuration and explicit mock-plan assertions. Raw output formatting still has its own check.
- Require the same resource families, configured values, dependency references, sensitive inputs, and outputs.
- Diagnose any intentional renderer limitation on both paths.
- Treat object storage and stateful interview-only requests as separate tests where Compose has no equivalent input.

Use the actual built CLI in PTY for at least **eight terminal journeys**: one complete
web+DB+Redis path per provider; AWS cheapest EC2-box; AWS balanced App Runner;
mixed API/worker; invalid-answer correction; cancellation. Compare their outputs
against the same catalog expectations. Scripted coverage alone is not terminal coverage.

## 6. Mandatory Terraform verification in CI

Terraform validation checks syntax and internal consistency with installed provider
schemas; it does not validate remote cloud APIs or prove deployment behavior.
Use `init -backend=false` before `validate`. [HashiCorp validate reference](https://developer.hashicorp.com/terraform/cli/commands/validate)

### Required job design

Add a `terraform-verification` job to `.github/workflows/ci.yml` with provider
matrix `[aws, gcp, azure]`, Node 24, and `fail-fast: false`. Keep the existing
Node 22.12/24 quality matrix. Move authoritative Terraform integration execution
into the new job so the general quality job is not duplicating every provider download.

GitHub's matrix supports separate jobs for these combinations. Each provider job
must report its own case counts and failures. [GitHub matrix documentation](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/run-job-variations)

Required steps:

1. Checkout, setup Node, `npm ci`, and build the distributable CLI.
2. Install Terraform **1.9.8**, retaining the current pinned baseline, through `hashicorp/setup-terraform@v3` with `terraform_wrapper: false`.
3. Run `terraform version -json`; assert expected version and usable binary. Verify Python 3 for PTY tests.
4. Set `DODEPLOY_REQUIRE_TERRAFORM=1`, `DODEPLOY_TEST_PROVIDER=<matrix provider>`, `TF_IN_AUTOMATION=1`, and `TF_INPUT=0`.
5. Prepare a provider plugin cache and test lockfile. Cache key includes OS/architecture, Terraform version, provider, and lockfile hash.
6. Run the Terraform integration and mock-plan suites plus PTY journeys applicable to that provider.
7. Emit a case report with expected, executed, passed, failed, skipped, initialization, validation, and mock-plan counts.
8. Fail the job if counts disagree, any required case skips, or any subprocess fails/times out.
9. Upload case reports, JUnit output, generated HCL, validation JSON, and sanitized logs even on failure.
10. Document the provider jobs as required PR checks; branch-protection configuration is a separate repository-settings action, not accomplished by workflow YAML alone.

Disabling the setup action's wrapper preserves native subprocess output for JSON
parsing. [setup-terraform usage](https://github.com/hashicorp/setup-terraform#usage)

### Per-fileset checks

For every successfully generated standard, successful edge, target-specific, and
interview-parity fileset:

~~~bash
terraform -chdir=<case-directory> fmt -check -diff -recursive
terraform -chdir=<case-directory> init -backend=false -input=false -no-color -lockfile=readonly
terraform -chdir=<case-directory> validate -json
terraform -chdir=<case-directory> test -no-color
~~~

- Check raw output formatting; do not silently repair it with `fmt` before declaring success. Make scoped renderer formatting corrections where the new gate reveals failures. [HashiCorp fmt reference](https://developer.hashicorp.com/terraform/cli/commands/fmt)
- Copy the applicable test provider lockfile into each generated directory before initialization.
- Install the real provider plugin selected by that lockfile; `validate` must not run against a fake hand-written schema.
- Record initialization and validation separately; a registry/network failure is a failed validation run, not “Terraform unavailable, skipped.”
- Require `valid: true`, `error_count: 0`, and successful process exit. Report warnings; allow only explicitly reviewed warning identifiers/messages.
- Invalid/non-JSON output is a failure, with sanitized stderr included.
- Add test-only `.tftest.hcl` files after the production output inventory check.
- Every test run must explicitly use `command = plan` and mock every referenced provider. Never rely on Terraform test's default apply behavior.
- Supply synthetic input variables and explicit mock data for values whose real format matters, such as AWS partition, AMI IDs, and ARNs.
- Assert public/private ingress, dependencies, images, commands, datastore engines/versions, storage resources, outputs, and expected absence of unsupported resources.
- Avoid asserting computed values that remain unknown during a plan; assert configured references/attributes or use supported explicit overrides.
- Use test syntax supported by pinned Terraform 1.9.8. Do not copy newer documentation features into tests without verifying compatibility.

Terraform provider mocks allow tests without real credentials or resource creation.
[HashiCorp provider mocking documentation](https://developer.hashicorp.com/terraform/language/tests/mocking)
These checks provide HCL/schema and configuration evidence. Actual cloud deployment,
registry reachability, regional availability, runtime connectivity, and measured cost
remain separate concerns; CI reports must not label them as verified.

### Local behavior without Terraform

- `npm test` executes all parser, normalization, interview, render, contract, and CLI tests without requiring Terraform.
- Dedicated `npm run test:terraform` is strict: absence of Terraform returns nonzero with installation instructions.
- General test runs must not silently claim Terraform validation. Report “not executed” separately from semantic assertions.
- Provide an optional documented container command using pinned `hashicorp/terraform:1.9.8` for already-generated files. Installation/container use is a later implementation choice, not performed during this planning task.
- CI executes the strict path; no `skipIf(!terraformAvailable)` or conditional success is allowed there.
- Record baseline case counts after catalog expansion and require them in CI to catch accidental test removal.

## 7. Structured CLI contract and file behavior

Implement schema and JSON mode together, through shared command result objects.

Proposed result fields: `schemaVersion: "1.0"`, `command`, `status`,
`provider` when applicable, `diagnostics`, `recommendations`, `files`,
`deferred`, and `checks` for doctor. Diagnostic entries include stable `code`,
`stage`, `severity`, `message`, and relevant service/input location.

- Status: `success`, `deferred`, or `error`. Cancellation remains process exit 130.
- Exit 0: completed supported/deferred generation; `deferred` prevents confusion with deployment-ready output.
- Exit 1: fatal input, validation, rendering, or writing error.
- In JSON mode, stdout contains exactly one JSON document without banner or ANSI text.
- Initially require `--no-interview` for generation with `--json`; reject an interactive combination with a corrective message. Human interview behavior remains separate.
- Doctor reports Terraform absence as advisory for generation; the dedicated strict validation runner treats it as fatal.
- Fatal renderer diagnostics stop generation before any write.
- Existing output collisions fail by default; explicit `--force` may replace generated paths only. Preserve unrelated files and never recursively delete the output directory.
- Track optional AWS artifacts: switching from EC2/App Runner to Fargate cannot silently leave active stale `.tf` resources. Refuse reuse when stale generated files exist, or require an explicit reviewed cleanup action.
- Preview reports the intended files and diagnostics without filesystem writes. Add a minimal `--dry-run` after collision behavior is proven; do not introduce content-hash manifests without demonstrated need.

## 8. Implementation tasks and exact ownership

All steps below are future work. The current change is only this plan.

### Task 1: Catalog and meaningful local assertions

**Files:** Create `tests/scenarios/catalog.mjs`,
new fixtures listed above, and `tests/render/scenario-semantics.test.ts`.
Modify `src/providers/types.ts` to export `ProviderId = CloudProvider["id"]`
for later catalog, validation, and interview interfaces.
Extend existing focused Compose and runtime tests rather than duplicating their assertions.

**Interface:** `Scenario` contains `id`, `fixture`, `providers`,
`expectedOutcome`, `expectedFiles`, `expectedDiagnostics`,
`expectedDeferred`, and optional `interviewRecipe`.
Export `scenarios: readonly Scenario[]` and
`scenariosFor(provider: "aws" | "gcp" | "azure"): readonly Scenario[]`.

- [ ] Add 20 standard scenarios and all E01–E24 variants with explicit expected outcomes.
- [ ] Require unique IDs, existing fixture files, and provider expectations for every catalog entry.
- [ ] Assert normalized input and provider semantics, forbidden resources, and secret redaction.
- [ ] Add larger-stack rerun tests: same inputs produce the same files and diagnostic ordering.
- [ ] Run focused fixture and semantic suites; resolve actual defects surgically.
- [ ] Acceptance: every service and unsupported requirement is accounted for; passing does not depend on six-file counts.

### Task 2: Strict Terraform helper, expanded suites, and CI gate

**Files:** Create `tests/helpers/terraform.ts`,
`tests/terraform/scenarios.test.mjs`, `tests/terraform/harness-failures.test.mjs`,
`tests/terraform/mock-plan.test.mjs`, `tests/terraform/locks/<provider>/.terraform.lock.hcl`,
`tests/terraform/contracts/<provider>/*.tftest.hcl`, and `vitest.terraform.config.ts`.
Modify `vitest.config.ts`, `package.json`, `.github/workflows/ci.yml`,
and the two existing mixed Terraform suites.

**Interfaces:** `verifyTerraform(dir: string, options: { provider: ProviderId; strict: true }): Promise<TerraformCheckResult>`.
Return stage results, exit codes, parsed diagnostics, version, and log paths;
throw/fail on missing binary, timeouts, or unsuccessful checks.
`TerraformCheckResult` records formatting, initialization, validation, and mock-plan outcomes.

- [ ] Isolate integration files in the dedicated config; general semantic tests stay always-on.
- [ ] Add strict missing-binary, bad-HCL, invalid-schema/reference, invalid-JSON, timeout, and initialization-failure tests.
- [ ] Add locked provider initialization and mock plan assertions for catalog scenarios.
- [ ] Preserve all existing PostgreSQL/MySQL and AWS target cases; do not replace coverage with only new smoke cases.
- [ ] Add `test:terraform` package command; strict runner excludes its failure-simulation fixtures from normal case counts.
- [ ] Add provider CI matrix and an assertion that no required case was skipped or omitted.
- [ ] Upload failure artifacts and document local missing-Terraform behavior.
- [ ] Acceptance: deliberately corrupted output turns required CI red; clean catalogs have matching expected/executed counts.

### Task 3: Command result schema and JSON interface

**Files:** Create `src/cli-result.ts` and `tests/cli-json.test.ts`.
Modify `src/cli.ts`, `src/generate.ts`, `src/ir/schema.ts`,
`src/doctor.ts` only where needed, and `tests/generate.test.ts`.

**Interface:** Export a Zod `commandResultSchema` and inferred `CommandResult`
using Section 7. Reuse that object for human and JSON renderers.

- [ ] Test success, deferred output, unreadable/invalid input, unknown provider/budget, fatal render diagnostics, and doctor advisory checks.
- [ ] Add `--json` to all three commands; guarantee parseable stdout and stable diagnostic codes.
- [ ] Preserve existing human output and exit behavior where compatible with fatal-error correctness.
- [ ] Test JSON/interview conflict and unsupported schema version handling in consumers.
- [ ] Acceptance: agents can determine completed/deferred/failed work without scraping prose.

### Task 4: Adaptive interview and shared network reconstruction

**Files:** Modify `src/interview/interview.ts`, `src/interview/driver.ts`,
`src/interview/clack-driver.ts`, `src/ir/schema.ts`, `src/generate.ts`.
Create `src/interview/options.ts`, `src/ir/network.ts`,
`tests/interview/options.test.ts`, and extend current interview tests.
Update `src/compose/normalize.ts` to use the same network reconstruction helper.

**Interfaces:** `eligibleTargets(input: { provider: ProviderId; budget: Budget; unit: ComputeUnit; persistent: boolean }): TargetOption[]`.
Use the `ProviderId` exported by Task 1.
Define `TargetOption` in `src/interview/options.ts` with `id`, `label`, `rationale`,
`limitations: string[]`, and optional `computeTarget: ComputeTarget` for AWS.
Its IDs are `aws:fargate`, `aws:apprunner`, `aws:ec2`,
`gcp:cloud-run-service`, `gcp:cloud-run-job`, and `azure:container-app`.
Do not insert GCP/Azure IDs into the existing AWS-only `ComputeTarget` enum.
Represent an unsupported stateful path as a diagnostic and an explicit deferred
choice, rather than a fictitious implemented target.
Add optional `execution: "continuous" | "one-shot"` to the compute IR for explicit
interview intent; web/worker/stateful remain service roles. Do not infer process
lifetime from arbitrary command text. Compose-assisted parity asks the same
lifetime question where needed; absent intent remains unknown and is disclosed
when a provider mapping assumes finite execution.

`deriveNetwork(compute: ComputeUnit[], datastores: Datastore[], storage: StorageNode[], base: NetworkIR): NetworkIR`
preserves explicit topology settings and recalculates inferred ingress/dependency information.
A recording test driver exposes prompts and supplied options; invalid scripted selections fail immediately.

- [ ] Test I01–I16, all engine/storage choices, all provider/budget combinations, and target exclusion reasons.
- [ ] Collect per-service images/ports/roles and repeated datastore records; add advanced questions only when requested.
- [ ] Add provider-aware region defaults, validation/retry, and final confirmation.
- [ ] Recompute dependencies after declining ingress/datastores; reject unsupported selections explicitly.
- [ ] Do not silently collect unsupported new fields that renderers then ignore.
- [ ] Acceptance: web+PostgreSQL+Redis is fully describable; image/port/dependency gaps from the probes are closed or explicitly deferred.

### Task 5: Compose parity and real CLI interview suites

**Files:** Create `tests/interview/parity.test.ts`,
`tests/cli-interview.test.ts`, `tests/helpers/cli-pty.py`,
`tests/helpers/cli-pty.ts`, and catalog interview recipes.
Use Python stdlib `pty`, `subprocess`, and `selectors`; no new product runtime dependency.
Exclude the built-CLI PTY test file from the default Vitest config and include it
in `vitest.terraform.config.ts`, where the CI build runs first. Add a separate
`test:interview-cli` command that builds and runs that file locally without
requiring Terraform; report Terraform verification separately in this local mode.

**Interfaces:** `runCliInterview(args: string[], steps: { prompt: string; keys: string }[]): Promise<{ exitCode: number; transcript: string }>`.
Wait for each expected prompt before sending keys; set a total timeout, terminate hung children,
normalize ANSI only for assertions, and preserve a sanitized raw transcript for debugging.

- [ ] Add 24 parity recipes with exact matching project/provider/target/runtime inputs.
- [ ] Compare canonical IR, recommendations, deferred requirements, and Terraform configurations.
- [ ] Exercise eight required actual CLI terminal journeys, including flags, correction, and cancellation.
- [ ] Assert scripted response exhaustion and no unexpected prompts.
- [ ] Add both output filesets to strict Terraform validation; require all PTY success outputs to validate too.
- [ ] Acceptance: same representable requirements reach equivalent Terraform; terminal tests catch prompt/keyboard regressions.

### Task 6: Output protection and preview

**Files:** Modify `src/render/write.ts`, `src/generate.ts`, `src/cli.ts`,
`tests/render/write.test.ts`, and `tests/cli.test.ts`.

- [ ] Pin collisions, unrelated files, stale optional target artifacts, partial failures, and explicit replacement behavior in tests.
- [ ] Preflight collision checks before writing any file.
- [ ] Add `--force` replacement of named generated files without deleting unrelated content.
- [ ] Add minimal preview using the same render result and diagnostics; no files are written.
- [ ] Acceptance: rejected writes leave existing content unchanged; preview and generation agree on intended files.
- [ ] Do not promise transactional rollback on all filesystem failures unless a tested staging/rename implementation provides it.

### Task 7: Replace smoke-only evidence with honest reports

**Files:** Modify `scripts/eval-ai-cli.mjs`; create `evals/ai-cli/tasks.json`,
`evals/ai-cli/README.md`, and a separate model experiment runner only after model access is configured.

- [ ] Retain a small smoke command, but consume catalog cases and include assertion results, stderr, timeouts, diagnostics, and validation-layer status.
- [ ] Runner uses the Rust binary and plain Node ESM; if it later imports catalog modules, import `.mjs` directly (no `tsx`).
- [ ] Make failed assertions nonzero even when the CLI exited 0.
- [ ] Record cold setup separately from warm CLI timings; use 10 measured runs after warmup for timing-only samples.
- [ ] Add controlled model experiments specified below.
- [ ] Acceptance: reports distinguish CLI operation, Terraform verification, requirement coverage, and actual LLM evidence.

### Task 8: MCP decision and optional adapter

**Files if justified:** `src/mcp/server.ts`, `tests/mcp/parity.test.ts`,
and package/bin configuration. This is conditional future work, not required to complete earlier phases.

- [ ] Identify at least one intended client that needs registered tools rather than shell invocation.
- [ ] Reuse shared analysis/generation results and eligibility logic; never parse CLI prose in the server.
- [ ] Expose `analyze_compose` and preview-oriented `generate_terraform`; make filesystem writes an explicit tool action.
- [ ] Require CLI/MCP result parity, invalid-input handling, redaction, and cancellation/error tests.
- [ ] Acceptance: adapter solves a documented client-access gap without duplicating provider logic.

## 9. Actual LLM evaluation protocol

The smoke runner cannot measure model preference. Use a separate, explicitly
configured experiment with frozen model/version, prompts, tool descriptions,
repository revision, provider locks, and budgets. Do not put paid model calls in
ordinary PR CI.

Initial task set: C01, C03, C04, C05, C07, C08, C12, C14, C18, a secret/escaping
edge case, an unsupported deployment requirement, and a small bespoke Terraform
fragment. Include both Compose conversion and at least one no-file interview task.

Two primary conditions:

1. **Direct:** model authors Terraform using the task requirements and validation tools.
2. **Assisted:** model may use DoDeploy, its docs/interview, and the same validation tools, then repair the result.

Use 12 tasks × 3 repeated runs × 2 conditions = **72 primary runs**.
Rotate provider assignments consistently across repeats. For preference claims,
add a third condition with both approaches available and no instruction to choose
one: **36 free-choice runs**. Forced tool use does not establish preference.

Use the same 5-minute wall-time limit, 20-action limit, and 8,000 output-token
limit per run. Record actual total tokens, including tool outputs and retries,
rather than assuming CLI generation is token-free overall. Record model setup
failures separately from task failures.

Measure:

- Terraform formatting/schema pass rate and mock-plan requirement assertions.
- Fraction of explicit task requirements satisfied; unsupported requirements honestly identified.
- Public/private exposure, secret leakage, missing dependency/configuration, and unintended resources.
- Total elapsed time, model input/output tokens, tool calls, repair rounds, and final deferred work.
- For free-choice runs, initial tool selection and whether the final answer retained or replaced generated Terraform.
- Optional blind human review of repair effort using the same predefined rubric.

Publish raw counts, paired differences, and uncertainty rather than one invented
overall usability score. An initial adoption signal is improved correctness, or
at least 20% lower median token usage with no observed correctness drop; 36 paired
runs remain exploratory and do not establish universal model behavior.

## 10. Completion checks and review focus

- [ ] All 20 standard scenarios and E01–E24 variants have explicit expectations and provider applicability.
- [ ] Every valid generated fileset is accounted for in strict Terraform CI; required execution has zero skips.
- [ ] Broken HCL, provider-schema errors, undeclared references, and failing configuration assertions make CI fail.
- [ ] Local reports state that Terraform checks did not execute when it is absent; semantic checks still run.
- [ ] No-file interview handles mixed services, multiple datastores, images, ports, dependencies, and provider-aware defaults.
- [ ] Option sets narrow by capability; budget only changes ranking.
- [ ] 24 paired scenarios and eight actual CLI terminal journeys pass; all success outputs receive Terraform verification.
- [ ] Deferred stateful/storage/secret/network work remains explicit and is excluded from deployment-complete claims.
- [ ] JSON output distinguishes success/deferred/error; fatal render errors write no files.
- [ ] Existing/unrelated output survives rejected writes; stale AWS target files cannot alter later configurations unnoticed.
- [ ] LLM results are measured separately from CLI timings; MCP remains conditional.
- [ ] This plan remains uncommitted until the user explicitly changes that instruction.

Review highest-risk conditions first: missing Terraform falsely appearing green;
interview changes leaving stale network IR; valid HCL with missing runtime ingress;
different input paths losing secrets or dependencies; optional target files remaining
active after target changes. Each has an owning task and test cases above.

## References for implementation

- [Terraform validate](https://developer.hashicorp.com/terraform/cli/commands/validate)
- [Terraform init](https://developer.hashicorp.com/terraform/cli/commands/init)
- [Terraform fmt](https://developer.hashicorp.com/terraform/cli/commands/fmt)
- [Terraform test and provider mocks](https://developer.hashicorp.com/terraform/language/tests/mocking)
- [Terraform test configuration](https://developer.hashicorp.com/terraform/language/tests)
- [setup-terraform](https://github.com/hashicorp/setup-terraform)
- [GitHub Actions matrix](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/run-job-variations)
- [GitHub Actions artifacts](https://docs.github.com/en/actions/how-tos/writing-workflows/choosing-what-your-workflow-does/storing-and-sharing-data-from-a-workflow)
