# Providers, rules, and renderer mappings

DoDeploy supports `aws`, `gcp`, and `azure`. Recommendations come from provider rule functions; Terraform output comes from provider renderers. They share a ProjectIR but are not identical: a recommendation names the intended managed service even when the renderer only emits a `TODO(dodeploy)` placeholder.

All work is local. DoDeploy never calls cloud APIs, validates credentials, or provisions resources. Cost tiers (`free`, `low`, `medium`, `high`) are relative guidance, not price estimates.

## Capability summary

| Provider | Provider constraint | Default region | Explicit runtime targets | Recommendation rule IDs |
| --- | --- | --- | --- | --- |
| AWS | `hashicorp/aws ~> 5.0` | `us-east-1` | `fargate`, `apprunner`, `ec2` | `aws.compute.*`, `aws.datastore.*`, `aws.storage.*`, `aws.network.*`, `aws.secrets.*`, `aws.build.*`, `aws.gap.*` |
| GCP | `hashicorp/google ~> 6.0` | `us-central1` | none | `gcp.compute.*`, `gcp.datastore.*`, `gcp.storage.*`, `gcp.network.*`, `gcp.secrets.*`, `gcp.build.*`, `gcp.gap.*` |
| Azure | `hashicorp/azurerm ~> 4.0` | `eastus` | none | `azure.compute.*`, `azure.datastore.*`, `azure.storage.*`, `azure.network.*`, `azure.secrets.*`, `azure.build.*`, `azure.gap.*` |

## Recommendations

Every recommendation carries `ruleId`, `severity` (`suggestion`, `warning`, or `info`), `message`, `rationale`, and `costTier`. `accepted` is optional in the envelope and currently omitted by rules.

### AWS

| Rule ID | Trigger | Recommendation |
| --- | --- | --- |
| `aws.compute.web-fargate` | Web service with no target or `fargate` | ECS Fargate behind ALB (medium). |
| `aws.compute.worker-fargate` | Worker/cron with no target or `fargate` | ECS Fargate without ALB (medium). |
| `aws.compute.ec2-box` | Target `ec2` | Single EC2 box, cheapest/no HA (low). |
| `aws.compute.app-runner` | Target `apprunner` | App Runner for web + pushed image (low). |
| `aws.compute.stateful-ec2` | Stateful service | Warning: suggests EC2; Fargate cannot host stateful workloads. |
| `aws.datastore.postgres-rds` | Postgres | RDS PostgreSQL with optional version suffix (medium). |
| `aws.datastore.mysql-rds` | MySQL | RDS MySQL/MariaDB (medium). |
| `aws.datastore.redis-elasticache` | Redis | ElastiCache for Redis (medium). |
| `aws.datastore.mongodb-documentdb` | MongoDB | DocumentDB Mongo-compatible (medium). |
| `aws.gap.missing-database` | No datastores, but env/secret hints reference a DB | Warning: add RDS or confirm external endpoint (medium). |
| `aws.storage.shared-volume-efs` | Shared-volume storage | EFS (medium). |
| `aws.storage.static-s3` | Static-assets/uploads | S3 (+ CloudFront label for static assets) (low). |
| `aws.network.service-discovery-cloudmap` | `network.serviceDiscovery` | Cloud Map (low). |
| `aws.secrets.secrets-manager` | Any compute `secrets` key | Secrets Manager (low). |
| `aws.build.ecr` | Any compute `buildContext` | Info: ECR for builder services (free tier). |

### GCP

| Rule ID | Trigger | Recommendation |
| --- | --- | --- |
| `gcp.compute.web-cloudrun` | Web | Cloud Run (low). |
| `gcp.compute.worker-cloudrun` | Worker/cron | Cloud Run jobs (low). |
| `gcp.compute.stateful-gce` | Stateful | Warning: Compute Engine; no stateful Cloud Run. |
| `gcp.datastore.postgres-cloudsql` | Postgres | Cloud SQL PostgreSQL (medium). |
| `gcp.datastore.mysql-cloudsql` | MySQL | Cloud SQL MySQL (medium). |
| `gcp.datastore.redis-memorystore` | Redis | Memorystore for Redis (medium). |
| `gcp.datastore.mongodb-no-native` | MongoDB | Warning: no native managed MongoDB; Atlas/self-managed (medium). |
| `gcp.gap.missing-database` | No datastores + DB hints | Warning: add Cloud SQL or confirm external endpoint (medium). |
| `gcp.storage.shared-filestore` | Shared-volume storage | Filestore (medium). |
| `gcp.storage.static-gcs` | Static-assets/uploads | Cloud Storage (+ Cloud CDN label for static assets) (low). |
| `gcp.network.service-discovery-dns` | `network.serviceDiscovery` | Internal Cloud DNS / Service Directory (low). |
| `gcp.secrets.secretmanager` | Any compute `secrets` key | Secret Manager (low). |
| `gcp.build.artifactregistry` | Any `buildContext` | Info: Artifact Registry (free tier). |

### Azure

| Rule ID | Trigger | Recommendation |
| --- | --- | --- |
| `azure.compute.web-containerapps` | Web | Azure Container Apps (medium). |
| `azure.compute.worker-containerapps` | Worker/cron | Container Apps (medium). |
| `azure.compute.stateful-vmss` | Stateful | Warning: VM Scale Sets; Container Apps does not support stateful host workloads. |
| `azure.datastore.postgres-flexible` | Postgres | Azure Database for PostgreSQL Flexible Server (medium). |
| `azure.datastore.mysql-flexible` | MySQL | Azure Database for MySQL Flexible Server (medium). |
| `azure.datastore.redis-cache` | Redis | Azure Cache for Redis (medium). |
| `azure.datastore.mongodb-cosmos` | MongoDB | Cosmos DB Mongo API (medium). |
| `azure.gap.missing-database` | No datastores + DB hints | Warning: add Flexible Server or confirm external endpoint (medium). |
| `azure.storage.shared-files` | Shared-volume storage | Azure Files (medium). |
| `azure.storage.static-blob` | Static-assets/uploads | Azure Blob Storage (+ Azure CDN label for static assets) (low). |
| `azure.network.service-discovery-privatedns` | `network.serviceDiscovery` | Private DNS (low). |
| `azure.secrets.keyvault` | Any compute `secrets` key | Key Vault (low). |
| `azure.build.acr` | Any `buildContext` | Info: Azure Container Registry (free tier). |

Gap detection looks at secret keys containing `DATABASE_URL`, `DB_`, `POSTGRES`, `MYSQL`, `REDIS`, `MONGO` (case-insensitive) or env values containing connection URLs (`postgres://`, `postgresql://`, `mysql://`, `maria://`, `redis://`, `mongo://`).

## Renderer mappings

### Compute and storage

| Input | AWS rendered | GCP rendered | Azure rendered |
| --- | --- | --- | --- |
| Web (`web`) | ECS Fargate (`compute.tf`) + ALB for routable public TCP ports; or single EC2 (`ec2.tf`) if target `ec2`; or App Runner (`apprunner.tf`) if target `apprunner`. | Cloud Run v2 service (`compute.tf`); first public TCP port only; `INGRESS_TRAFFIC_ALL`. | Container App (`compute.tf`) with external ingress for first public TCP port; `min_replicas = 1` only when no external ingress. |
| Worker / cron | Fargate service without ALB (unless target `ec2`/`apprunner` in a hand-written spec). | Cloud Run v2 job (`compute.tf`); no ingress. Workers map to finite jobs, not long-running workers (interview warns). | Container App without ingress (`min_replicas = 1`). |
| Stateful | Deferred: warning + `TODO(dodeploy)` in `compute.tf`; no EC2/ASG output. Recommendation mentions EC2/ASG only. | Deferred: warning + TODO; no GCE output. | Deferred: warning + TODO; no VM/VMSS output. |
| Postgres / MySQL | `aws_db_instance` (`data.tf`), `db.t3.micro`, 20 GB, `dodeploy` user, `var.db_password`, `publicly_accessible = false`, private subnet group. | `google_sql_database_instance` (`data.tf`), `db-f1-micro`, Enterprise edition, private IP/private network peering. | `azurerm_postgresql_flexible_server` or `azurerm_mysql_flexible_server` (`data.tf`), `B_Standard_B1ms`, zone `1`, `var.db_password`; TODO + warning for firewall/VNet integration. |
| Redis | `aws_elasticache_cluster` (`data.tf`), `cache.t3.micro`, 1 node, private subnet group. | `google_redis_instance` (`data.tf`), 1 GB, authorized network. | `azurerm_redis_cache` (`data.tf`), Basic C1, non-SSL port disabled. |
| MongoDB | `aws_docdb_cluster` + `aws_docdb_cluster_instance` (`data.tf`), `db.t3.medium`. | Deferred: section fails to render (no native managed service) → warning + TODO. | Deferred: Cosmos DB not rendered → warning + TODO. |
| `other` datastore engine | Falls through the renderer's non-PG/MySQL/Redis branch and emits DocumentDB block; not a distinct mapping. | Deferred as unsupported managed datastore → warning + TODO. | Deferred as Cosmos DB → warning + TODO. |
| Object storage (static-assets/uploads) | S3 bucket + public access block (all four public blocks true); no CDN resource. | GCS bucket with `uniform_bucket_level_access = true`, `force_destroy = false`; no CDN resource. | Storage account (Standard LRS) + private blob container per node; no CDN resource. Storage account only emitted when object storage nodes exist. |
| Shared/local volume | Deferred TODO + warning; no EFS resource emitted despite EFS recommendation. | Deferred: Filestore warning/TODO; no Filestore resource. | Deferred: Azure Files warning/TODO; no file share emitted. |
| Secrets | Warning + `TODO(dodeploy)` for each secret key; env value omitted for secret keys. Secrets Manager not rendered. | Warning + TODO; Secret Manager not rendered. | Warning + TODO; Key Vault not rendered. |
| Build context / missing image | `${label}_image` variable + TODO in compute/EC2/App Runner; ECR not rendered, no build/push. | `${label}_image` variable + TODO; Artifact Registry not rendered. | `${label}_image` variable + TODO; ACR not rendered. |

### AWS details and limits

- Default compute target is Fargate when `target` is absent. `fargate` and `ec2` are always valid; `apprunner` is valid only for web services with public ports and an ECR/public ECR image (`public.ecr.aws/...` or containing `.dkr.ecr.`). Stateful units are skipped from target routing.
- Fargate: VPC, internet gateway, two public + two private subnets across two AZs, one NAT gateway (with a cost comment), public/private route tables, ECS execution IAM role and managed policy, ECS cluster, task definitions (`awsvpc`, Fargate CPU/memory snapped to supported pairs from 256/512 to 16384/32768), one ECS service per unit with `desired_count = 1` in private subnets. Port mappings unique by container port/protocol; non-secret env inlined; entrypoint rendered as container `entryPoint`, command as `command`; task execution role does not get Secrets Manager permissions.
- ALB routing is emitted only for Fargate web units with public TCP ports that have a host port: host port must be unique across the Fargate public ports, and a unit can have at most five public TCP ports. Protocol is assumed HTTP (comment in HCL). Unsupported routes (UDP, ambiguous host port, too many ports) produce a render warning and `# TODO(dodeploy)` line in `network.tf`. One ALB, target group, and HTTP listener per route, with target group type `ip`. Security-group ingress opens the ALB host port to `0.0.0.0/0` and forwards to the container port.
- Security groups are emitted for every compute unit, datastore, and rule endpoint. Network ingress rules are derived from Compose/interview/spec dependency edges (`network.securityGroupRules`); AWS ALB→service rules are added from public routes. Service discovery emits a Cloud Map private DNS namespace `<project>.local` and one service per compute unit when `network.serviceDiscovery` is true.
- EC2 target: one `aws_instance.box` (`t3.small`, latest Amazon Linux 2023 x86_64 AMI, public subnet, public IP) installing Docker via user-data and running containers with `docker run -d --restart unless-stopped`. It is a single point of failure and has no auto-scaling group/HA despite the stateful recommendation text. Only public ports are published; host ports are deduplicated, user-data values escape HCL template markers, and secret keys are escaped/omitted with TODOs. Public ports open in a dedicated security group. The standard VPC/NAT/private subnets remain emitted; an info diagnostic notes private subnets/NAT are unused by EC2-only computes.
- App Runner: `aws_apprunner_service` per App Runner unit in `apprunner.tf`; service name `<project>-<label>`, repository type `ECR` (with App Runner ECR access role) or `ECR_PUBLIC` for `public.ecr.aws` images, container port = first public TCP port (fallback first port/`8080`), quoted env keys, `command` as `start_command`. Entrypoint is unsupported and dropped with a warning. No ALB/security-group routing is emitted for App Runner; its public URL comes from service ingress defaults. Secret env keys are omitted with TODO notes.
- Fargate task-size rounding emits a warning when requested CPU/memory are not a supported combination. Runtime healthcheck metadata is captured in IR but not translated into provider-specific health checks.
- Secret-key heuristic at Compose normalization: env keys containing `PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, or `CRED` (case-insensitive) are listed in `secrets`. Their values are omitted from generated environment blocks and replaced with TODOs; non-secret env values are inlined.
- Network fields: AWS output uses hard-coded two AZ subnets and `10.0.0.0/16` from `var.vpc_cidr`; `availabilityZones` is not varied in the AWS renderer.

### GCP details and limits

- Network: enabled APIs (`compute`, `run` when non-stateful compute exists, `sqladmin`/`servicenetworking` when Postgres/MySQL exists, `redis` when Redis exists), custom VPC/subnetwork, private services peering for Cloud SQL. No DNS/Service Directory resources despite the recommendation.
- Cloud Run services: web units use `INGRESS_TRAFFIC_ALL` only when a public TCP port exists, otherwise `INGRESS_TRAFFIC_INTERNAL_ONLY`; worker/cron map to Cloud Run v2 jobs with no ingress and private-ranges VPC access. VPC access uses private-ranges egress and max 3 instances for services. Only the first public TCP port is rendered; additional public ports (and UDP/extra ports) produce warnings. Entrypoint maps to `command`, command maps to `args`. Non-secret env inlined in env blocks; secret keys removed and TODO-tagged. Stateful units deferred.
- Cloud SQL uses private IP and private service networking connection; version resolution maps to `POSTGRES_<major>` or `MYSQL_<major>_<minor>`. Memorystore Redis is 1 GB with authorized network. MongoDB/unsupported managed datastores produce a section warning + TODO in `data.tf`. Filestore is not emitted; shared/local volumes produce warning + TODO.
- Object storage creates one GCS bucket per static-assets/uploads node with uniform bucket-level access; no Cloud CDN resource. Artifact Registry, Secret Manager, and service discovery DNS are recommendation-only.

### Azure details and limits

- Network: resource group, VNet with `var.vpc_cidr`, one subnet derived via `cidrsubnet(var.vpc_cidr, 8, 1)`, and a Container Apps environment. No explicit VNet integration for the environment; database connectivity/firewall/private DNS is not wired. `network.serviceDiscovery` is only a recommendation (Private DNS) with no rendered resource.
- Container Apps: web units with a public TCP port get an external ingress targeting that first public port; other units have no ingress and set `min_replicas = 1`. Only one target port is supported; extra public ports/UDP produce warnings. `cpu`/`memory` are snapped to supported consumption pairs with a warning when adjusted (defaults 0.5/1024 MiB). Non-secret env inlined; secret keys omitted with TODO notes. Entrypoint → `command`, command → `args`. Stateful units deferred.
- Postgres/MySQL Flexible Server resources use `B_Standard_B1ms`, zone 1, SQL admin login `dodeploy`/`var.db_password`, and a leading TODO plus render warning that firewall/private DNS/VNet integration must be configured manually. Redis Cache Basic C1 disables non-SSL port. MongoDB/Cosmos and unsupported engines deferred with warning + TODO in `data.tf`.
- Object storage: storage account (`Standard`/`LRS`) + one private blob container per node; no CDN resource. Azure Files is deferred; no file share resource. ACR and Key Vault are recommendation-only. Outputs cover services, databases, and Redis only (no storage bucket output).

## Database version resolution

Datastore solution versions are normalized for provider resource fields (`data.tf`):

| Engine | Accepted parsed versions | Default when absent/invalid | Provider formatting |
| --- | --- | --- | --- |
| PostgreSQL | Major 10–17 for AWS/GCP; major 11–17 for Azure | `16` | AWS/Azure `"16"`; GCP `"POSTGRES_16"`. |
| MySQL | Families `5.7`, `8.0`, `8.4` | `8.0` | AWS `"8.0"`; GCP `"MYSQL_8_0"`; Azure maps `8.0` to `"8.0.21"`, otherwise family string. |

Version raw values must have a numeric prefix; known container suffix tags ending in `-alpine*`, `-bookworm`, `-bullseye`, `-trixie`, or `-oracle(linux)*` are accepted (`16.3-alpine3.20` → `16`). Unknown/pre-release/custom versions emit a warning and fall back to the default; review compatibility before applying. Redis version is not parameterized in rendered resources.

## Shared limitations and deferred work

- No renderer emits stateful VM/ASG/GCE/VMSS deployments, persistent volume mounts (EFS/Filestore/Azure Files), secret manager resources, container registries, or image build/push pipelines. These are diagnostics + TODOs, reported in `deferred`.
- Some recommendations are intentionally ahead of renderer coverage: Cloud CDN/Azure CDN, Secrets Manager/Secret Manager/Key Vault, ECR/Artifact Registry/ACR, service discovery on GCP/Azure, and shared-volume services. Do not treat a recommendation as proof a resource exists.
- Extra public ports: AWS can create multiple ALB routes for Fargate web services subject to host port limits; GCP/Azure expose only one public TCP target port and warn about the rest. UDP public ports are not exposed on Fargate ALB/Cloud Run/Container Apps.
- Duplicate Terraform labels are checked across compute, datastore, storage, and cross-category names after sanitization; collisions produce a render error (`duplicate_label_error`), suppress affected derived output, and generation writes nothing. Terraform-safe identifier fallback prefixes digit-leading labels and maps empty labels to `app`; GCP/Azure cloud resource names are provider-sanitized.
- Recommendation and renderer ordering is deterministic and byte-for-byte golden-tested; see [testing.md](testing.md).
