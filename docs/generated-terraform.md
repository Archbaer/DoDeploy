# Generated Terraform

`generate` renders an in-memory file map, then either writes it or returns it in a preview. Output is intended as a reviewed starter, not a complete deployment. DoDeploy itself never runs Terraform.

## Files

Default output directory: `dodeploy-infra` (`-o/--out` overrides). Always emitted:

| File | Contents |
| --- | --- |
| `providers.tf` | Terraform required provider constraints and provider block: AWS `hashicorp/aws ~> 5.0`, GCP `hashicorp/google ~> 6.0`, Azure `hashicorp/azurerm ~> 4.0` (+ `hashicorp/random ~> 3.0` when AWS/Azure naming uses `random_id`). AWS/GCP pass `var.region`; Azure has `features {}`. `Budget::production` adds a partial S3, Cloud Storage, or Azure backend; see [Supported backend settings](persistent-settings.md#supported-backend-settings). |
| `variables.tf` | `project_name` (default `meta.name`), `region` (default `meta.region`), `vpc_cidr` (default `10.0.0.0/16`), required sensitive `db_password` with **no default**, plus AWS/Azure `environment`, AWS `redis_password`/`certificate_arn`/`alarm_email`, per-secret sensitive variables for provider secret injection, and `<label>_image` variables only where no ACR/ECR path applies (e.g. GCP or no-registry cases). |
| `network.tf` | Provider network/resources: AWS VPC, public/private subnets, IGW, NAT gateway, route tables, ALB/listeners/target groups (Compose health checks, optional `certificate_arn` HTTPS), security groups with scoped ingress/egress, Cloud Map discovery/rules, and route TODO comments. GCP project APIs, VPC/subnetwork, private-services peering when SQL exists. Azure locals/random suffix, resource group, VNet, Container Apps /23 subnet, delegated Postgres/MySQL subnets, private DNS zones/links, Container Apps environment, and ACR/identity/role when local images exist. |
| `compute.tf` | Workload resources: AWS ECS cluster, execution role/policy, task definitions, Fargate services, stateful TODO; GCP Cloud Run v2 services/jobs, stateful TODO; Azure Container Apps, stateful TODO. Non-secret env inline (with AWS Cloud Map / Azure internal FQDN rewrites); secret keys use provider secret injection (AWS Secrets Manager/ECS, GCP Secret Manager, Azure Container Apps) or TODO comments for other targets. |
| `data.tf` | Datastores and object storage: AWS subnet groups, Secrets Manager secrets/versions, RDS (reconciled usernames/db names, backups/lifecycle), ElastiCache replication group (TLS/AUTH), DocumentDB blocks, S3 buckets/public-access blocks, volume TODOs; GCP Cloud SQL/Memorystore, GCS buckets, deferred datastore/volume TODOs; Azure Flexible Server/MySQL + database resource, Redis Cache (TLS), storage account/private containers, Cosmos/volume TODOs. |
| `outputs.tf` | Provider-specific endpoints/names. AWS: ALB DNS, EC2 public IP, App Runner URLs, DB/cache/DocumentDB endpoints, bucket names. GCP: Cloud Run service URLs, Cloud SQL private IP, Redis host, bucket names. Azure: Container App FQDNs, DB FQDNs, Redis hostname (no storage output). |

AWS conditionally appends:

| File | Emitted when | Contents |
| --- | --- | --- |
| `ec2.tf` | At least one compute unit has target `ec2` | `aws_security_group.ec2_box`, `aws_instance.box` (`t3.small`, AL2023 x86_64 AMI, public subnet/public IP), user-data docker install and `docker run` commands. Single point of failure; no ASG/HA. |
| `apprunner.tf` | At least one compute unit has target `apprunner` | App Runner ECR access role/policy, `aws_apprunner_service` per unit, repository type ECR or ECR_PUBLIC, env/start command, secret TODOs. |

Rendered order is deterministic. HCL attribute alignment is normalized and strings/comments are escaped (`json_string`, HCL `quote`, Terraform label sanitization). No timestamps or output paths are embedded.

### Variables you may need to supply

```bash
export TF_VAR_db_password='...'                 # declared on every provider, even with no DB
export TF_VAR_redis_password='...'              # AWS ElastiCache AUTH token when Redis exists
export TF_VAR_certificate_arn='arn:aws:acm:...' # optional; enables ALB HTTPS 443 + HTTP 80 redirect
export TF_VAR_api_image='registry.example/api:tag'  # GCP / no-registry cases
cd dodeploy-infra
terraform fmt -check
terraform init -backend=false
terraform validate
terraform plan
```

AWS production deployments with public Fargate services require `certificate_arn`, and AWS production monitoring requires `alarm_email`. Additional AWS datastores have separate password variables. See [aws.md](aws.md).

`db_password` (and `redis_password` when Redis exists) have no defaults; set them or remove unused variables. AWS/Azure local/build images use rendered ECR/ACR paths (push images manually; comments provide guidance); GCP creates Artifact Registry and uses `${service}_image` variables; see [GCP deployments](gcp.md). Production budget adds a partial remote backend — pass `-backend-config` or switch backend as appropriate.

For Azure production deployment, restricted database users, remote state, and upgrades of existing deployments, see [Azure deployment and migration](azure-migration.md).

## Write, preview, and error behavior

- Normal generation writes all rendered files into `--out`; CLI result `files` lists written Terraform basenames. It also writes `.dodeploy-manifest.json`, which records SHA-256 checksums of the generated files. Commit this manifest with the Terraform files.
- Regeneration updates unchanged generated files and removes generated files that are no longer emitted. Unrelated files, including custom Terraform and Terraform state, are preserved.
- If a generated file was modified, or an existing file is not tracked by the manifest and differs from the new output, generation stops before changing any files. `--force` permits overwriting or removing those conflicting regular files. Identical untracked files are adopted without `--force`.
- Symbolic links and directories at generated file paths are always rejected. An invalid manifest must be restored or reviewed before retrying.
- For existing deployments, generate into a separate directory with `--previous-out` and review the saved plan before applying. Preserve supported infrastructure settings with [persistent upgrade settings](persistent-settings.md) and use the provider-specific migration guides linked in [the documentation index](README.md#start-here).
- Preview (`--preview`, Rust) returns `preview: {filename: content}` and `files` names; it does not create the output directory. It reports destination conflicts, including manually modified files, unmanaged files, and provider changes, as deferred items. It also includes a line diff for each changed existing file. Diffs are limited in length and redact some sensitive values; review the full files before sharing preview output.
- Checksums treat CRLF and LF line endings as equivalent; generated Terraform and the manifest are written with LF endings. Other edits remain protected unless `--force` is supplied. Commit generated files with LF endings.
- Save recurring customizations in [persistent upgrade settings](persistent-settings.md).

## Regeneration diagnostics

When regenerating an existing deployment, or generating with `--previous-out`, DoDeploy compares the previous and new configuration. It reports removed stateful resources, changes to the Terraform backend, and changes to the region or budget as deferred items. These diagnostics also appear in previews, NDJSON, and MCP results, and `--fail-on-deferred` fails when they are present. The diagnostics allow intentional changes to be written; back up data and review a saved Terraform plan before applying. A generated `moved` block accounts for a resource that moved to another generated address.

DoDeploy also scans custom `.tf` and `.tf.json` files in the output directory, or in the directory specified by `--previous-out`, for references to removed resources and input variables. A diagnostic names the custom file and the missing addresses. The custom file itself is preserved. Terraform `moved` and `removed` blocks used for migration are excluded from this check. Custom files that cannot be read, such as symbolic links, produce a diagnostic asking you to inspect them manually.
- Render-stage `error` diagnostics (notably duplicate Terraform labels after sanitization) abort generation before any file is written; result status is `error`, exit `1`.
- A write failure reports `output.write_failed` (stage `write`) and exits `1`. All files are staged before replacement. If a replacement fails, DoDeploy restores the previous files and reports any rollback failure. Individual file replacements are atomic; a process or machine crash can still interrupt a multi-file update.
- Empty/unsupported renderer sections become warnings + `# TODO(dodeploy): section "<name>" failed to render` in place of content rather than silently disappearing.

## Deployment metadata and stable passwords

The output manifest records the provider, budget, region, generator version, and the password variable assigned to each datastore. It stores variable names only, never password values. Earlier manifests that contain only checksums remain readable; DoDeploy recovers their provider and password mappings from the previously generated Terraform. The same recovery applies to legacy Terraform without a manifest.

For a new deployment, a single database uses `db_password`, and a single AWS Redis datastore uses `redis_password`. When a new deployment starts with several databases, each uses `<name>_admin_password`; several AWS Redis datastores each use `<name>_redis_password`. GCP gives each new Cloud SQL instance its own root password in the same way. Datastores added during regeneration receive dedicated password variables.

Regeneration preserves the recorded mapping when datastores are added, removed, or reordered. Existing GCP instances that shared `db_password` retain that variable so their deployed passwords do not change. Removed datastores remain recorded in the manifest: restoring the same datastore restores its mapping, and a different datastore does not receive the removed datastore's password variable.

When upgrading into a separate directory, pass `--previous-out <existing-directory>` (MCP: `previousOut`) to carry the existing password mappings and persistent settings into the new directory. This reads the previous deployment without changing it.

## Switching providers

DoDeploy refuses to generate a different cloud provider into an existing deployment directory, including legacy output without a manifest. `--force` does not approve a provider change. Generate into a new output directory and use separate Terraform state. To approve replacing the configuration in the same directory, pass `--allow-provider-change` (MCP: `allowProviderChange`). Terraform state and custom files are still preserved, so initialize the approved configuration with separate state.

When `--provider` overrides the provider in a JSON spec, DoDeploy resets the region to the destination provider's default and reports the change. Pass `--region <region>` (MCP: `region`) to select another destination region. The `fargate`, `ec2`, and `apprunner` compute targets are supported only on AWS; remove them from specs for GCP or Azure.

## `TODO(dodeploy)` and `deferred`

After rendering, every generated file is scanned for lines containing `TODO(dodeploy)`. Trimmed matching lines are returned in `deferred`, followed by diagnostics that explicitly report manual requirements. Repeated warnings and deferred items are reported once. If any exist:

- `CommandResult.status` is `"deferred"` (exit `0`).
- Human output lists deferred items and tells you to review them before `terraform apply`.
- `--preview` also reports deferred items.

Common deferred categories:

| Category | Example behavior |
| --- | --- |
| Stateful workloads | Warning + TODO in `compute.tf` with persistent deployment instructions; no VM/VMSS/ASG/GCE resource. Brokers and search engines rendered as ordinary containers also produce a TODO. |
| Persistent volumes | Warning + TODO in `data.tf`; no EFS/Filestore/Azure Files attachment or mount path. |
| Secrets | AWS/Azure inject secrets (Secrets Manager/ECS task secrets/IAM or Container Apps `secret`/`secret_name`), including Docker `*_FILE=/run/secrets/*` translated to base env/DSN variables; GCP mounts file secrets or injects Secret Manager values; App Runner injects Secrets Manager references; EC2 retrieves secrets at startup and mounts file secrets at their original paths. |
| Image build/push | AWS emits ECR repos and uses `<repository_url>:<tag>`; Azure emits ACR + user-assigned identity/AcrPull and uses `${login_server}/repo:tag`. Pushing images remains a manual step (guidance comment); GCP emits Artifact Registry and a `${service}_image` variable + TODO. |
| Unsupported public routes | AWS Fargate UDP/ambiguous/>5-public-port routes get a warning + `# TODO(dodeploy)` in `network.tf`. GCP/Azure extra public ports or UDP get warning diagnostics and no route for those ports. |
| Datastores | GCP MongoDB, Azure Cosmos/MongoDB, unsupported managed engines get external setup instructions + TODO in `data.tf`. Azure Postgres/MySQL now emits database resources, delegated subnet/private DNS, and VNet integration; remaining wiring is deferred only where unsupported. |
| Service discovery / secrets / registries | AWS Cloud Map FQDN rewrite + Secrets Manager + ECR and Azure Container Apps internal FQDN/secret/ACR are rendered; GCP rewrites service addresses and creates Secret Manager and Artifact Registry resources; some target-specific connections remain deferred. |

Direct Compose secret mounts and `env_file` are described in [Compose secrets and environment files](security.md#compose-secrets-and-environment-files).

TODO comments are HCL comments. Names interpolated into them are escaped so newlines/quotes cannot break out into HCL; Rust provider tests assert secret values are not printed (`rust/src/providers/*/tests.rs`). On GCP, valid secret files are mounted. On AWS EC2, valid secret files are mounted at their original paths. On AWS Fargate, App Runner, and Azure, secret `_FILE` translation removes the file-path env and injects the base env variable (`DATABASE_DSN`, `REDIS_DSN`, or a sensitive variable); verify the application reads the base variable when not using a file mount.

### Reporting manual requirements from providers

Providers can report manual work in either of two ways:

- Emit a `# TODO(dodeploy): ...` comment in generated Terraform. Use this when the operator should see the requirement in the infrastructure files.
- Add `Diagnostic::manual_requirement(DiagnosticStage::Render, message)` to `RenderResult.diagnostics`. Use this when the requirement should appear in CLI, JSON, and MCP results without adding a Terraform comment.

Both forms are included in `deferred` and cause `--fail-on-deferred` to exit with status 1. Describe the affected service or datastore and the action required. Do not include secret values. Remove the requirement when the provider implements the feature. Ordinary warnings remain warnings during normal generation and also block `--strict-production`, so provider-specific warnings are covered without changing the shared generator.

### Strict production checks

```bash
dodeploy generate docker-compose.yaml --provider aws --budget production --no-interview --strict-production
```

`--strict-production` includes all default deferred items, every warning diagnostic, and shared checks for image publishing, datastore initialization, secret-file delivery, stateful workloads, persistent volumes, AWS EC2 and App Runner secrets, optional AWS TLS certificates, and partial remote backends. If any remain, the command exits with status 1. Like `--fail-on-deferred`, it still writes the generated files or returns the preview so that the operator can review them. The flag checks whichever budget is selected; combine it with `--budget production` for production infrastructure. A provider-specific requirement replaces the corresponding generic shared check. GCP file secrets that are mounted do not produce a translation warning; relocated mounts and unresolved connections still report their own requirements.

The generator cannot observe manual actions performed later. After reviewing the requirements, complete them during deployment and use the normal generation command for subsequent regeneration.

### Images, registries, and database initialization

When generated Terraform contains container registries, `outputs.tf` includes `dodeploy_container_registries`, a map from registry resource addresses to registry URLs, unless existing provider outputs already expose every registry. Create the registries first, build and push images using each service's original build settings, and then deploy the applications.

Managed datastores provide their own persistent storage for standard data volumes. DoDeploy does not transfer custom datastore commands, entrypoints, builds, or initialization and configuration mounts. Each discarded setting produces a warning and a deferred item. Create required registries first and push the application images, create databases and networking, then run initialization scripts and database migrations through a private connection before starting applications. See the provider-specific credential and deployment guidance.

## Safety defaults in output

- AWS RDS and DocumentDB use encrypted storage and final snapshots; RDS has `publicly_accessible = false` with backup retention (production adds Multi-AZ/deletion protection); SQL/cache/DocumentDB subnet groups use private subnets; ElastiCache uses TLS, at-rest encryption, and AUTH token; S3 buckets have all four public-access blocks set true. ALB/task security-group egress is scoped to the VPC plus TCP 443; ALB health checks follow Compose HTTP healthchecks.
- GCP Cloud SQL disables public IPv4, uses a private network/peering, and enables backups; production adds regional HA, TLS, redundant Cloud Run instances and deletion protection; GCS buckets use uniform bucket-level access; Cloud Run non-web services use internal-only ingress; web services expose only the first public TCP port.
- Azure blob containers are `private`; Redis `non_ssl_port_enabled = false` and TLS 1.2; Container Apps expose public ingress only for public TCP ports (internal ingress otherwise), enforce TLS (`allow_insecure_connections = false`), translate health probes, and VNet-integrate the environment; Flexible Server uses delegated subnet/private DNS with public access disabled; local images use ACR + AcrPull identity.
- Public ingress is explicit (Compose public port mapping, interview `public-ports`, spec `ports[].public`), and AWS ALB/EC2 security groups open intended public ports to `0.0.0.0/0`. AWS ALB uses HTTP on Compose host ports unless `certificate_arn` is set (then HTTPS 443 + HTTP 80 redirect); Azure Container Apps terminate TLS on 443. Application auth/WAF is not generated — add it before exposing PII. With multiple public routes and `certificate_arn`, HTTPS listeners remain on each unique Compose host port (no host routing). Review protocol/TLS/certificates before applying.
- No cloud credentials are configured. `Budget::production` emits partial S3, Cloud Storage, or Azure backend blocks requiring `-backend-config` at init; non-production leaves state local. Terraform state and credentials remain the user's responsibility.

## Validation in CI

CI verifies generated filesets for all providers on Terraform 1.9.8: `terraform fmt -check -diff -recursive`, `terraform init -backend=false -input=false`, `terraform validate`, and `terraform test` with `mock_provider` and synthetic variables (a mocked plan). This checks HCL syntax/semantics and planned reference wiring without cloud credentials or deployment. See [testing.md](testing.md) and [ci.md](ci.md).

## Review checklist

1. Read `diagnostics` and `deferred`; search for `TODO(dodeploy)` in all files.
2. Verify region, provider constraints, project naming, CIDR/subnets, and instance sizes.
3. Provide `TF_VAR_db_password`, `TF_VAR_redis_password` when Redis is present, registry image pushes (ECR/ACR), and any secret/DSN variables; check any remaining TODO keys.
4. Review public ingress (set `certificate_arn` for AWS HTTPS), application auth/WAF, IAM, backups/HA, and cost settings.
5. Run `terraform fmt`, `init`, `validate`, and `plan`; inspect the plan before any manual `apply`.

Provider-specific mapping details and limitations: [providers.md](providers.md).
