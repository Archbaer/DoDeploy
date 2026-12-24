# Generated Terraform

`generate` renders an in-memory file map, then either writes it or returns it in a preview. Output is intended as a reviewed starter, not a complete deployment. DoDeploy itself never runs Terraform.

## Files

Default output directory: `dodeploy-infra` (`-o/--out` overrides). Always emitted:

| File | Contents |
| --- | --- |
| `providers.tf` | Terraform required provider constraint and provider block: AWS `hashicorp/aws ~> 5.0`, GCP `hashicorp/google ~> 6.0`, Azure `hashicorp/azurerm ~> 4.0`. AWS/GCP pass `var.region`; Azure provider has `features {}` and resources use `var.region`. |
| `variables.tf` | `project_name` (default `meta.name`), `region` (default `meta.region`), `vpc_cidr` (default `10.0.0.0/16`), required sensitive `db_password` with **no default**, and one required `<label>_image` variable per compute unit that has no image (build-context or unknown-image services). |
| `network.tf` | Provider network/resources: AWS VPC, public/private subnets, IGW, NAT gateway, route tables, ALB/listeners/target groups when routable, per-resource security groups/ingress rules, Cloud Map discovery if requested, and route TODO comments. GCP project APIs, VPC/subnetwork, private-services peering when SQL exists. Azure resource group, VNet, one `/24` subnet, Container Apps environment. |
| `compute.tf` | Workload resources: AWS ECS cluster, execution role/policy, task definitions, Fargate services, stateful TODO; GCP Cloud Run v2 services/jobs, stateful TODO; Azure Container Apps, stateful TODO. Non-secret env inline; secret keys replaced by TODO comments. |
| `data.tf` | Datastores and object storage: AWS subnet groups, RDS/ElastiCache/DocumentDB blocks, S3 buckets/public-access blocks, volume TODOs; GCP Cloud SQL/Memorystore, GCS buckets, deferred datastore/volume TODOs; Azure Flexible Server/Redis Cache, storage account/private containers, Cosmos/volume TODOs. |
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
export TF_VAR_api_image='registry.example/api:tag'  # for services with no image
cd dodeploy-infra
terraform fmt -check
terraform init -backend=false
terraform validate
terraform plan
```

`db_password` has no default; set it or remove the variable if no managed database uses it. Image values for services with `buildContext` or no image are required variables and are covered by `TODO(dodeploy)` build/push notes.

## Write, preview, and error behavior

- Normal generation writes all rendered files into `--out`; CLI result `files` lists written basenames.
- Preview (`--preview`, Rust) returns `preview: {filename: content}` and `files` names; it does not create the output directory.
- Render-stage `error` diagnostics (notably duplicate Terraform labels after sanitization) abort generation before any file is written; result status is `error`, exit `1`.
- A write failure reports `output.write_failed` (stage `write`) and exits `1`. Rendering is completed before writing, but the write loop itself is not a cross-file transaction.
- Empty/unsupported renderer sections become warnings + `# TODO(dodeploy): section "<name>" failed to render` in place of content rather than silently disappearing.

## `TODO(dodeploy)` and `deferred`

After rendering, every generated file is scanned for lines containing `TODO(dodeploy)`. Trimmed matching lines are returned in `deferred`. If any exist:

- `CommandResult.status` is `"deferred"` (exit `0`).
- Human output lists deferred items and tells you to review them before `terraform apply`.
- `--preview` also reports deferred items.

Common deferred categories:

| Category | Example behavior |
| --- | --- |
| Stateful workloads | Section warning + TODO in `compute.tf`; no VM/VMSS/ASG/GCE resource. |
| Persistent volumes | Warning + TODO in `data.tf`; no EFS/Filestore/Azure Files attachment or mount path. |
| Secrets | Per-service warning + TODO naming the secret key; value omitted; no Secrets Manager/Secret Manager/Key Vault resource. |
| Image build/push | `${service}_image` variable with inline `# TODO(dodeploy): build & push this image`; no registry resource. |
| Unsupported public routes | AWS Fargate UDP/ambiguous/>5-public-port routes get a warning + `# TODO(dodeploy)` in `network.tf`. GCP/Azure extra public ports or UDP get warning diagnostics and no route for those ports. |
| Datastores | GCP MongoDB, Azure Cosmos/MongoDB, unsupported managed engines get section warnings + TODO in `data.tf`. Azure Postgres/MySQL emits a leading TODO for firewall/VNet/private DNS wiring. |
| Service discovery / secrets / registries | Recommendation-only in several providers; no resources emitted. |

TODO comments are HCL comments. Names interpolated into them are escaped so newlines/quotes cannot break out into HCL; Rust provider tests assert secret values are not printed (`rust/src/providers/*/tests.rs`).

## Safety defaults in output

- AWS RDS `publicly_accessible = false`; SQL/cache/DocumentDB subnet groups use private subnets; S3 buckets have all four public-access blocks set true.
- GCP Cloud SQL disables public IPv4 and uses a private network/peering; GCS buckets use uniform bucket-level access; Cloud Run non-web services use internal-only ingress; web services expose only the first public TCP port.
- Azure blob containers are `private`; Redis `non_ssl_port_enabled = false`; Container Apps ingress is only emitted for web services with a public TCP port.
- Public ingress is explicit (Compose public port mapping, interview `public-ports`, spec `ports[].public`), but AWS ALB/EC2 security groups open those intended public ports to `0.0.0.0/0`. ALB assumes HTTP; review TLS/HTTPS, certificates, WAF, and application protocol before applying.
- No cloud credentials or state backend are configured. Terraform state and credentials remain the user's responsibility.

## Validation in CI

CI verifies generated filesets for all providers on Terraform 1.9.8: `terraform fmt -check -diff -recursive`, `terraform init -backend=false -input=false`, `terraform validate`, and `terraform test` with `mock_provider` and synthetic variables (a mocked plan). This checks HCL syntax/semantics and planned reference wiring without cloud credentials or deployment. See [testing.md](testing.md) and [ci.md](ci.md).

## Review checklist

1. Read `diagnostics` and `deferred`; search for `TODO(dodeploy)` in all files.
2. Verify region, provider constraints, project naming, CIDR/subnets, and instance sizes.
3. Provide `TF_VAR_db_password`, image URIs, and plan for secret injection for each TODO key.
4. Review public ingress, TLS, IAM, backup/retention, and cost settings.
5. Run `terraform fmt`, `init`, `validate`, and `plan`; inspect the plan before any manual `apply`.

Provider-specific mapping details and limitations: [providers.md](providers.md).
