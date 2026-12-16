# Interview and protocols

`generate` is interactive by default. The interview fills gaps in a Compose-derived ProjectIR or collects a new project from scratch, then feeds the same provider rules, renderer, diagnostics, and deferred scanner as non-interactive generation. This page covers the shared question model, question catalog, TTY driver, and NDJSON protocol.

For one-shot automation prefer `--no-interview` (Compose) or `--spec` (Rust). Use `--protocol ndjson` only when the agent must ask clarifying questions.

## Modes

| Mode | Invocation | TTY required? | Output |
| --- | --- | --- | --- |
| Human TTY (cliclack) | `generate ...` | yes | Interactive prompts; `why`/`details` printed to stderr; files/report to stdout. |
| Plain JSON rejection | `generate ... --json` with interview | — | Fails with `interview.json_unsupported`; guarded to preserve the TS contract. |
| Non-interactive | `generate PATH --provider ... --no-interview [--json]` | no | Writes files (or preview on Rust). |
| Spec | Rust `generate --spec FILE\|- [--preview] [--json]` | no | No interview; writes or returns preview. |
| NDJSON | Rust `generate ... --protocol ndjson [--json]` | no | Line-delimited `question`, `error`, `result` events; client answers on stdin. |

Plain non-TTY stdin (for example CI or `</dev/null`) fails fast with diagnostic code `interview.tty_required` and exit `1`, telling you to use `--no-interview` or a protocol. TTY cancellation with Ctrl+C/Escape prints `Interview cancelled` and exits `130`. Declining the greenfield `final-review` confirm is treated as an interview failure (`interview cancelled at final review`) with exit `1`, not a 130 cancellation.

## Flow selection

```mermaid
flowchart TD
  S[generate] --> P{Compose path or spec?}
  P -->|spec| N[Non-interactive spec]
  P -->|compose path| I[Interview adapts to detected IR]
  P -->|no path| G[Greenfield interview]
  G --> R[Region]
  R --> SVC[Services: add-service loop]
  SVC --> DS[Datastores: datastore-add loop]
  DS --> DEP[Dependencies per service]
  DEP --> PUB[public-ports if any public port]
  PUB --> VOL[keep-volumes if shared/local volumes]
  VOL --> ST[storage-assets/kind if no storage]
  ST --> FR[final-review confirm]
  FR --> OUT[Rules → render → write/deferred]
  I --> META[provider/budget if unset, region]
  META --> FILL[Fill missing compute/datastores/volumes/storage]
  FILL --> OUT
```

### Greenfield (`generate` without a Compose path)

- Project name comes from `--name` or defaults to `app`. Empty/whitespace names fail before the interview.
- If `--provider`/`--budget` are supplied, those questions are skipped; otherwise they are asked.
- `region` is always asked; blank keeps the shown default. Defaults adapt to provider when the provider selection changes: AWS `us-east-1`, GCP `us-central1`, Azure `eastus`.
- Services are collected in a loop (`add-service` defaults to true on the first iteration, false after). At least one service is required; zero services fails with `add at least one service before generation`.
- Per service: name, role/kind, image intent (`pushed`, `build`, or `unknown`), image URI or build context (trimmed; blank means deferred), public/internal port intent, AWS target selection (if AWS and non-stateful), persistent volume intent. Names must be unique after tf_name sanitization across services, datastores, and storage. Stateful services get a deferred warning; GCP workers get a warning that they map to Cloud Run jobs. AWS target options are filtered by role/public ports/image and ordered by budget; declining `public-ports` downgrades App Runner targets to Fargate with an info diagnostic.
- Datastores are collected in a loop. Managed datastores become IR nodes with `detected: false`; external/declined ones add an info diagnostic and no resource; managed MongoDB adds a warning and is not added because current renderers do not support it.
- Dependencies are comma-separated names from already-collected services/datastores; unknown names are omitted with a warning. Known names drive derived security-group rules.
- Storage defaults: no object storage unless the user says yes; `static-assets` and `uploads` can be chosen separately or as `both` (two nodes).
- `final-review` summarizes services, datastores, public ingress, and deferred warnings; declining cancels without writing.

### Compose-adaptive (`generate docker-compose.yaml`)

- No `final-review` for this path. Provider is not asked when the IR source is Compose; `--provider` still overrides it.
- `budget` is asked unless supplied. `region` is asked.
- If Compose produced no compute units (for example only datastore services), `workload` selects containers vs VMs, `service-names` adds comma-separated names, and `service-type` sets one role (VMs force `stateful`).
- Missing AWS targets are asked with `service-target`. Stateful units get a deferred warning; GCP workers get a warning that they map to Cloud Run jobs (finite execution, not a continuously running worker).
- Detected public ports trigger `public-ports`; declining makes all ports non-public and downgrades App Runner targets to Fargate.
- Missing datastores trigger `need-database` and `database-engine` (single datastore named after the engine). Existing detected datastores trigger `manage-datastore` per item; declining removes it and records an info diagnostic.
- Shared/local volumes trigger `keep-volumes`; declining removes them with info diagnostics.
- Empty storage triggers `storage-assets` and `storage-kind`.
- If edits changed anything, `meta.source` becomes `mixed`; otherwise it stays `compose`.

## Question model and explanatory metadata

Every driver shares one `Question` model, serialized in the NDJSON `question` event (with `type: "question"` added):

| Field | Type | Notes |
| --- | --- | --- |
| `id` | string | Stable question key used to correlate answers; repeated IDs mean a re-prompt or loop iteration. |
| `kind` | `text` \| `select` \| `confirm` | Determines answer value type. |
| `prompt` | string | Human-facing question text. |
| `why` | string | Explanation of what the answer controls. |
| `details` | string[] | Optional notes; omitted when empty. |
| `options` | array | Select only; each `{value, label, hint?, description?}`. Current catalog populates `value`, `label`, `hint`; `description` is omitted. |
| `default` | string \| boolean | Optional default (for example region `"us-east-1"`, confirms true/false). Select questions currently omit it. |
| `state` | object | Omitted if empty. Keys: `name`, `provider`, `budget`, `region`, `source`, `services`, `datastores`, `storage` (counts at prompt time). |

TTY behavior: before the cliclack prompt, the driver prints to stderr:

```text
  why: <question.why>
  note: <each details item>
```

cliclack text/select/confirm prompts use the same IDs, labels, hints, and defaults. `service-port` is validated as an integer 1–65535 with no leading zero/spaces; invalid input is re-prompted (TTY loops). In NDJSON, invalid input emits an error and re-emits the question.

## Question catalog

IDs are exact strings emitted on the wire.

| ID | Kind | Asked when / branch | Purpose |
| --- | --- | --- | --- |
| `provider` | select | Greenfield interview without `--provider` | Target cloud (`aws`, `gcp`, `azure`). |
| `budget` | select | No `--budget` supplied | `cheapest`, `balanced`, `production`; orders AWS targets and cost guidance. |
| `region` | text | Every interview | Region default per provider; blank keeps current default. |
| `workload` | select | Compose-adaptive with no compute units | Containers vs VMs (`vms` forces stateful). |
| `service-names` | text | Compose-adaptive after `workload` | Comma-separated service names to add. |
| `service-type` | select | Compose-adaptive after workload containers | Role for all named services. |
| `add-service` | confirm | Greenfield service loop | Continue adding a service; default true only when no services exist yet. |
| `service-name` | text | Greenfield per service | Unique non-blank name across services/datastores; duplicate is prompted again. |
| `service-kind` | select | Greenfield per service | `web`, `worker`, `cron`, `stateful`. |
| `service-image-kind` | select | Greenfield per service | `pushed`, `build` (deferred push), `unknown` (deferred image selection). |
| `service-image-value` | text | After image kind, unless `unknown` | Image URI for `pushed`; build context for `build`; blank/whitespace marks deferred (trimmed). |
| `service-public` | confirm | Web service | Expose publicly (adds public port / potential ALB/App Runner); default true. |
| `service-port` | text | Public web service | Port 1–65535; same value used for host and container. |
| `service-internal-port` | text | Private web service | Optional internal TCP port; invalid non-blank is omitted with warning. |
| `service-target` | select | AWS non-stateful target choice | Compatible targets, ordered by budget: cheapest `ec2, apprunner, fargate`; balanced/production `apprunner, fargate, ec2`. |
| `service-persistent` | confirm | Greenfield per service | Collect a shared-volume storage node; mounting remains deferred. |
| `service-volume-name` | text | After `service-persistent` yes | Volume name; blank defaults to `<service>-data`. |
| `datastore-add` | confirm | Greenfield datastore loop | Add another datastore; default true only when none exist yet. |
| `datastore-engine` | select | After `datastore-add` yes | `postgres`, `mysql`, `redis`, `mongodb`. |
| `datastore-name` | text | Greenfield datastore | Unique non-blank name. |
| `datastore-version` | text | Greenfield datastore | Optional version; blank uses provider default. |
| `datastore-managed` | confirm | Greenfield datastore | Managed cloud resource? No emits external info diagnostic; managed MongoDB warns and is not added. |
| `service-dependencies` | text | Greenfield after datastores | Comma-separated names used by service; unknown names omitted with warning. |
| `public-ports` | confirm | Interview when any public port exists | Expose via load balancer/public ingress; declining makes all ports internal and downgrades App Runner targets to Fargate. |
| `need-database` | confirm | Compose-adaptive with no datastores | Add one datastore node. |
| `database-engine` | select | After `need-database` yes | Engine for added datastore (named after engine). |
| `manage-datastore` | confirm | Compose-adaptive with detected datastores | Keep/provision managed resource for each detected datastore; declining removes it. |
| `keep-volumes` | confirm | Interview with shared/local volumes | Keep detected volumes as deferred storage nodes; declining removes them. |
| `storage-assets` | confirm | Interview when storage is empty | Serve static assets or uploads? |
| `storage-kind` | select | After `storage-assets` yes | `static-assets`, `uploads`, or `both`. |
| `final-review` | confirm | Greenfield only | Confirm summary before rendering; decline cancels without files. |

### AWS target eligibility

`service-target` options come from `compatible_targets(provider, kind, public_ports, image)`:

- Provider must be AWS; `stateful` has no target options and gets a deferred warning instead.
- `fargate` and `ec2` are always compatible for non-stateful roles.
- `apprunner` is added only for `web` with public ports and an image beginning `public.ecr.aws/` or containing `.dkr.ecr.`.
- Option order is by budget: `cheapest`: EC2, App Runner, Fargate; `balanced`/`production`: App Runner, Fargate, EC2 (App Runner absent if not eligible). Options remain filtered by role: workers have EC2 + Fargate only.
- If no AWS target supports a greenfield service's requirements, a warning is recorded and no target prompt is shown for it.

No AWS target question is asked for GCP/Azure (`targets: []` in capabilities).

## NDJSON protocol

Command: `dodeploy generate [PATH] --protocol ndjson [--json] [other generate flags]`.

- `--protocol ndjson` implies interview when `--spec` is absent; it works with piped stdin and does not require a TTY.
- `--json` is allowed with `--protocol ndjson` and emits **only** protocol events (no extra standalone envelope line).
- Other `--protocol` values return diagnostic `protocol.unsupported` (stage `input`), exit `1`. The flag's `--help` description still reads “not implemented in this build”; `ndjson` is implemented.
- Stdout is one JSON object per line. Client writes one line per answer on stdin. Blank input lines are ignored.
- Output event `type` values: `question`, `error`, `result`.

### Events

**Question** (server → client):

```json
{"type":"question","id":"region","kind":"text","prompt":"Region?","why":"...","details":["..."],"default":"us-east-1","state":{"budget":"balanced","datastores":0,"name":"demo","provider":"aws","region":"us-east-1","services":0,"source":"interview","storage":0}}
```

`type` is added to the flattened question fields (`id`, `kind`, `prompt`, `why`, optional `details`, `options`, `default`, `state`).

**Answer** (client → server):

```json
{"type":"answer","id":"region","value":""}
```

| Question kind | Accepted `value` |
| --- | --- |
| `text` | JSON string. Blank string is accepted (region uses default; others may default/validate). Port-format questions also accept a JSON integer from 1–65535; string ports must be digits 1–65535 with no leading zero or spaces (`"8080"`). |
| `select` | JSON string equal to one of the offered option `value`s. |
| `confirm` | JSON boolean. |

On a valid answer the server emits the next question (no separate acknowledgement). Retrying is only needed after an error event.

**Error** (server → client):

```json
{"type":"error","id":"<current-question-id>","code":"interview.invalid_answer","message":"...","hint":"..."}
```

| Code | Cause | What happens next |
| --- | --- | --- |
| `interview.invalid_answer` | Any line that is not a single-line JSON object, wrong `type` (not `answer`/`cancel`), missing `value`, mismatched `id`, wrong value type, port out of range/format, or select value not offered. | Error event is written, then the same current question is emitted again; loop continues. |
| `interview.eof` | Stdin closes while waiting for an answer. | Error event, then a `result` event with `status: "error"` and diagnostic `interview.failed`; process exits `1`. |
| `interview.cancelled` | Client sends `{"type":"cancel"}`. | Error event, then an error `result` event with diagnostic `interview.failed`; process exits `1`. |

**Result** (server → client final event):

```json
{"type":"result","schemaVersion":"1.0","command":"generate","status":"success","provider":"aws","diagnostics":[],"recommendations":[],"files":["providers.tf","variables.tf","network.tf","compute.tf","data.tf","outputs.tf"],"deferred":[]}
```

The result is the normal `CommandResult` envelope with `"type":"result"` added. `status` is `success`, `deferred`, or `error`. Early errors (unknown provider/budget, input conflict, usage parse errors in protocol mode) also emit a protocol `result` error event. Successful/deferred runs exit `0`; errors exit `1`.

### Transcript excerpt

Wire format is compact one-line JSON; pretty-printed below for readability. This is from a greenfield run with `--name demo --provider aws --budget cheapest`.

Question:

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

Client:

```json
{"type":"answer","id":"region","value":""}
```

After `add-service=true`, `service-name="api"`, `service-kind="web"`, `service-image-kind="pushed"`, `service-image-value="public.ecr.aws/nginx/nginx:latest"`, `service-public=true`, the server asks `service-port`:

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

Select question example shape:

```json
{
  "type": "question",
  "id": "service-kind",
  "kind": "select",
  "prompt": "Service role?",
  "why": "Controls runtime resource shape, whether ports are collected, and which AWS run targets are compatible.",
  "details": ["..."],
  "options": [
    {"value": "web", "label": "Web (serves HTTP traffic)", "hint": "Exposes HTTP ports and can sit behind a load balancer"},
    {"value": "worker", "label": "Worker (background jobs)", "hint": "Long-running background process without ingress"}
  ],
  "state": {"...": "..."}
}
```

(Options/details subset above is abbreviated; the real event contains all catalog options and full state map.)

## Protocol edge behavior

- `--spec` plus `--protocol ndjson`: spec wins over interview; the command skips questions and emits only the final `result` event.
- `--spec` plus Compose `PATH`: `input.invalid`, stage `input`.
- `--spec` missing/unreadable/invalid JSON: `input.invalid`, stage `spec`, exit `1`.
- Plain interview with `--json` (Rust or TS): `interview.json_unsupported`, stage `interview`, exit `1`.
- Rust `--interview` conflicts with `--no-interview` at argument parsing (`cli.usage_error` in JSON/protocol mode).
- `--protocol ndjson` with `--no-interview` still follows protocol mode when no spec because the protocol flag implies interview; prefer omitting `--no-interview` in that combination.
- Structured result envelope and diagnostic codes are documented in [cli-reference.md](cli-reference.md). Agent-oriented examples are in [agent-guide.md](agent-guide.md).
