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
| Web (`web`) | ECS Fargate (`compute.tf`) + ALB for routable public TCP ports with target-group health checks; or single EC2 (`ec2.tf`) if target `ec2`; or App Runner (`apprunner.tf`) if target `apprunner`. App-tier SG ingress comes from the dependency graph. | Cloud Run v2 service (`compute.tf`); first public TCP port only; `INGRESS_TRAFFIC_ALL`. | Container App (`compute.tf`) with ingress on every exposed service: external only for first public TCP port, internal (`external_enabled = false`) otherwise; production uses at least two replicas except for non-public cron services; other budgets use `min_replicas = 1` for internal services. Probes translate Compose healthchecks. |
| Worker / cron | Fargate service without ALB (unless target `ec2`/`apprunner` in a hand-written spec); internal SG ingress and Cloud Map env rewrite still apply. | Cloud Run v2 job (`compute.tf`); no ingress. Workers default to finite jobs and produce a deferred item. Set `dodeploy.execution: continuous` to create a continuously running Cloud Run worker pool. | Container App with internal ingress when ports exist; no ingress + `min_replicas = 1` when no ports. |
| Stateful | Deferred: warning + `TODO(dodeploy)` in `compute.tf` describing persistent storage and deployment options; no EC2/ASG output. Recommendation mentions EC2/ASG only. | Deferred: warning + TODO; no GCE output. | Deferred: warning + TODO; no VM/VMSS output. |
| Postgres / MySQL | `aws_db_instance` (`data.tf`), `db.t3.micro`, 20 GB, `username`/`db_name` reconciled from datastore env and app DSNs and validated for RDS, encrypted storage, separate administrator passwords per database, `publicly_accessible = false`, private subnet group, backup retention and final snapshot; production adds Multi-AZ/deletion protection. | `google_sql_database_instance` (`data.tf`), private IP/private network peering, databases and users, daily backups; production adds regional HA, TLS and deletion protection. | Flexible Server (`data.tf`) with reconciled admin login + database resource, delegated subnet, private DNS zone/link, public access disabled (explicitly for PostgreSQL; MySQL derives it from the delegated subnet), Container Apps `infrastructure_subnet_id`; production adds zone-redundant HA, backups, geo-redundant backup, and prevent-destroy. |
| Redis | `aws_elasticache_replication_group` (`data.tf`) with TLS (`transit_encryption_enabled`), at-rest encryption, AUTH token `var.redis_password`, private subnet group; production uses 2 nodes + failover/Multi-AZ, non-production 1 node. | `google_redis_instance` (`data.tf`), 1 GB, authorized network; production adds Standard HA, AUTH, TLS and persistence. | `azurerm_redis_cache` (`data.tf`) with non-SSL port disabled and TLS 1.2; Basic C1 non-production, Standard production with private endpoint, private DNS, public access disabled, and prevent-destroy; TLS DSN injected via Container Apps secret. |
| MongoDB | `aws_docdb_cluster` + `aws_docdb_cluster_instance` (`data.tf`), `db.t3.medium`, encrypted storage, backups and final snapshots; production adds deletion protection and a replica. | Deferred: TODO describes external MongoDB Atlas, Firestore with MongoDB compatibility, or Compute Engine setup. | Deferred: TODO describes external Cosmos DB for MongoDB, MongoDB Atlas, or virtual machine setup. |
| `other` datastore engine | Falls through the renderer's non-PG/MySQL/Redis branch and emits DocumentDB block; not a distinct mapping. | Deferred as unsupported managed datastore → warning + TODO. | Deferred as Cosmos DB → warning + TODO. |
| Object storage (static-assets/uploads) | S3 bucket + public access block (all four public blocks true); no CDN resource. | GCS bucket with `uniform_bucket_level_access = true`, `force_destroy = false`; no CDN resource. | Storage account (Standard LRS) + private blob container per node; no CDN resource. Storage account only emitted when object storage nodes exist. |
| Shared/local volume | Deferred TODO + warning; no EFS resource emitted despite EFS recommendation. | Deferred: Filestore warning/TODO; no Filestore resource. | Deferred: Azure Files warning/TODO; no file share emitted. |
| Secrets | Secrets Manager secret/version per key, ECS task `secrets` + execution-role `secretsmanager:GetSecretValue`; Fargate and App Runner translate `_FILE=/run/secrets/*` to the base env (e.g. `DATABASE_DSN`/`REDIS_DSN`), synthesized from RDS/Redis for DSNs, with a deferred item for each translated file secret. EC2 mounts valid secret files at their original paths. EC2 retrieves secrets at startup; App Runner uses `runtime_environment_secrets`. | Secret Manager environment variables and mounted secret files; dedicated service accounts with scoped access. | Container Apps `secret` + sensitive `var.<service>__<key>` + env `secret_name`; `_FILE=/run/secrets/*` is translated to base env with a deferred item; DSNs resolve to the original URL's datastore or an unambiguous dependency. |
| Build context / missing image | ECR repository per built, local, or missing image (immutable tags, scan on push), task/App Runner/EC2 image `<repository_url>:<tag>`; push remains manual guidance. Published Docker Hub and external registry images stay direct; digest pins are preserved. | Artifact Registry repository and `${label}_image` variable + TODO for local or missing images; published images and digests preserved. | ACR (Basic) + user-assigned identity + `AcrPull` role + app `identity`/`registry`; local/missing images use `${login_server}/repo:tag`. External registry images stay direct. |

### AWS details and limits

See [aws.md](aws.md) for deployment steps, production settings, and migration of existing deployments.

- Default compute target is Fargate when `target` is absent. `fargate` and `ec2` are always valid; `apprunner` is valid only for web services with public ports and an ECR/public ECR image (`public.ecr.aws/...` or containing `.dkr.ecr.`). Stateful units are skipped from target routing.
- Fargate: VPC, internet gateway, two public + two private subnets across two AZs, one NAT gateway, or one per AZ by default in production, public/private route tables, ECS execution IAM role and managed policy, ECS cluster, task definitions (`awsvpc`, Fargate CPU/memory snapped to supported pairs from 256/512 to 16384/32768), one ECS service per unit with `desired_count = 1`, or 2 in production except for cron services, in private subnets and deployment circuit-breaker rollback. Port mappings unique by container port/protocol; non-secret env inlined with Cloud Map FQDN rewrites; entrypoint rendered as container `entryPoint`, command as `command`; task `secrets` use Secrets Manager ARNs with an inline `secretsmanager:GetSecretValue` execution-role policy; CloudWatch log groups with budget-dependent retention + awslogs configured.
- ALB routing is emitted only for Fargate web units with public TCP ports that have a host port: host port must be unique across the Fargate public ports, and a unit can have at most five public TCP ports. Protocol is assumed HTTP. Unsupported routes (UDP, ambiguous host port, too many ports) produce a render warning and `# TODO(dodeploy)` line in `network.tf`. Target groups type `ip` with `health_check` path from Compose HTTP healthchecks (fallback `/`), interval/timeout/thresholds from the healthcheck; listener uses Compose host ports over HTTP unless `var.certificate_arn` is set (required in production); a single route then gets HTTPS 443 + HTTP 80 redirect, while multiple routes serve HTTPS on each route's unique Compose host port (ALB cannot bind multiple listeners to 443 and no host/path listener rules are generated). Public ingress emits a warning that TLS depends on `certificate_arn` and app auth/WAF is not added. Egress is scoped to `var.vpc_cidr` plus TCP 443 for services. External databases, caches, and brokers receive additional port-specific egress rules for the CIDRs configured in `dodeploy_external_egress_cidrs`; see [AWS connections](aws.md#external-databases-and-brokers).
- Security groups are emitted for every compute unit, datastore, and rule endpoint. Network ingress rules are derived from dependencies, `expose` ports, and URL/DSN env references (`network.securityGroupRules`), including app-tier paths such as proxy→gateway and gateway→orders/inventory/notifications; AWS ALB→service rules are added from public routes. Service discovery emits a Cloud Map private DNS namespace `<project>.local` and one service per compute unit when `network.serviceDiscovery` is true or a host variable refers to another service; Cloud Map names over 63 characters are shortened with a hash; every non-secret task env URL targeting another service is rewritten to the normalized Cloud Map name `<service>.<project>.local` (preserving port/path); host and port variables are rewritten to services or managed datastores.
- EC2 target: one `aws_instance.box` (`t3.small`, latest Amazon Linux 2023 x86_64 AMI, public subnet, public IP) installing Docker via user-data and running containers with `docker run -d --restart unless-stopped`. Multiple EC2 containers share the user-defined Docker network `dodeploy` and address each other by network alias. It is a single point of failure and has no auto-scaling group/HA despite the stateful recommendation text. Only public ports are published; host ports are deduplicated, user-data values escape HCL template markers, and supported secrets are retrieved from Secrets Manager at startup; unsupported secret names are escaped in TODO comments. Public ports open in a dedicated security group, which also receives rules for the databases and services used by EC2 containers; private ECR images use a scoped instance profile. Production generation rejects public EC2 ports. The standard VPC/NAT/private subnets remain emitted; an info diagnostic notes private subnets/NAT are unused by EC2-only computes.
- App Runner: `aws_apprunner_service` per App Runner unit in `apprunner.tf`; service name `<project>-<label>`, repository type `ECR` (with App Runner ECR access role) or `ECR_PUBLIC` for `public.ecr.aws` images, container port = first public TCP port (fallback first port/`8080`), quoted env keys, `command` as `start_command`. Entrypoint is unsupported and dropped with a warning. No ALB routing is emitted for App Runner; its public URL comes from service ingress defaults. Other services call App Runner through that HTTPS URL, and App Runner services that need private resources use a VPC connector and the service security group. Secret env keys use `runtime_environment_secrets` and a service-specific instance role; unsupported secret names produce TODO notes.
- Fargate task-size rounding emits a warning when requested CPU/memory are not a supported combination. Compose HTTP healthchecks map to ALB target-group health checks (non-HTTP healthchecks fall back to `/`). Naming uses `var.project_name` + `var.environment` (+ `random_id` where globally unique); production adds S3 remote-state backend, RDS Multi-AZ/deletion protection, Redis HA, and CloudWatch/SNS alarms.
- Secret-key heuristic at Compose normalization: env keys containing `PASS`, `SECRET`, `TOKEN`, `KEY`, `URL`, or `CRED` (case-insensitive), plus `*_FILE=/run/secrets/*`, are listed in `secrets`. AWS/Azure inject them through provider secrets/IAM; GCP injects them through Secret Manager; App Runner/EC2 inject supported secrets through scoped IAM roles; non-secret env values are inlined.
- Network fields: AWS output uses hard-coded two AZ subnets and `10.0.0.0/16` from `var.vpc_cidr`; `availabilityZones` is not varied in the AWS renderer.

### GCP details and limits

See [GCP deployments](gcp.md) for deployment steps, production settings, and upgrade instructions.

- Network: enabled APIs (`compute`, `run` when non-stateful compute exists, `sqladmin`/`servicenetworking` when Postgres/MySQL exists, `redis` when Redis exists, and IAM, Secret Manager, Artifact Registry and DNS as needed), custom VPC/subnetwork, private services peering for Cloud SQL. Internal service calls create a private Cloud DNS zone for `run.app`.
- Cloud Run services: web units use `INGRESS_TRAFFIC_ALL` only when a public TCP port exists, otherwise `INGRESS_TRAFFIC_INTERNAL_ONLY`; worker/cron map to Cloud Run v2 jobs with no ingress and private-ranges VPC access; workers explicitly configured for continuous execution use Cloud Run worker pools. VPC access uses private-ranges egress and max 3 instances for services; production keeps 2 to 10 instances. Only the first public TCP port is rendered; additional public ports (and UDP/extra ports) produce warnings. Entrypoint maps to `command`, command maps to `args`. Non-secret env inlined in env blocks; secret keys use Secret Manager. Stateful units deferred.
- Cloud SQL uses private IP and private service networking connection; version resolution maps to `POSTGRES_<major>` or `MYSQL_<major>_<minor>`. Cloud SQL backups are enabled for every budget. Memorystore Redis is 1 GB with authorized network. MongoDB/unsupported managed datastores produce an actionable warning + TODO in `data.tf`. Filestore is not emitted; shared/local volumes produce warning + TODO.
- Object storage creates one GCS bucket per static-assets/uploads node with uniform bucket-level access and public access prevention; no Cloud CDN resource.

### Azure details and limits

- Network: resource group, VNet with `var.vpc_cidr`, a /23 Container Apps subnet delegated to `Microsoft.App/environments`, and a workload-profiles environment using the Consumption profile. PostgreSQL and MySQL use delegated subnets and private DNS. Resource names derive from `project_name`/`environment` and `random_id` where global uniqueness is needed. Production defaults `environment` to `prod`; other budgets default to `dev`. Existing Consumption-only environments can be preserved with `azure_legacy_container_apps=true`. See [Azure deployment and migration](azure-migration.md).
- Container Apps: every unit with a port gets ingress; public TCP ports set `external_enabled = true` and target that port, others use internal ingress (`external_enabled = false`) targeting the valid `PORT` environment variable, or the first TCP port when `PORT` is absent or invalid. A valid `PORT` creates internal ingress even when no container port is declared. `allow_insecure_connections = false`; extra public ports/UDP warn. Production environments enable zone redundancy, and production services run at least two replicas, except non-public cron services. Readiness probes use Compose HTTP healthcheck paths (or TCP when opaque), and liveness TCP avoids dependency-chain restart loops; `cpu`/`memory` snap to supported pairs. Entrypoint → `command`, command → `args`. Stateful units deferred.
- Service discovery: addresses combine the target app name with the Container Apps environment's `default_domain`, including `.internal.` for internal apps. This avoids references between Container Apps and supports bidirectional calls. HTTP and HTTPS URLs become HTTPS, and WebSocket URLs become WSS. Unsupported protocols, mismatched ports, and remaining Compose service references produce warnings and deferred items.
- Host and port variables: conventional `*_HOST`, `*_HOSTNAME`, and paired `*_PORT` variables, plus PostgreSQL `PGHOST`/`PGPORT`, are rewritten when they identify a managed datastore or a Container App. Redis uses TLS port 6380; Container Apps use HTTPS port 443. External hosts and their ports remain unchanged. A standalone `PORT` retains the service's listening port.
- Names: service labels up to 21 characters and datastore labels up to 24 characters retain their previous names. Longer labels are truncated and receive a hash. Generation fails if final Azure names collide.
- Connections: `DATABASE_DSN` and `REDIS_DSN`, including their `_FILE` forms, resolve from the original URL, then from conventional host variables, dependencies, other connection URLs, or the only compatible datastore. External, mismatched, or ambiguous targets produce a sensitive user-supplied variable and a deferred item. The same synthesis applies to `DATABASE_URL`, `DATABASE_URI`, `DB_URL`, `DB_URI`, `DB_DSN`, `REDIS_URL`, `REDIS_URI`, and prefixed forms such as `ORDERS_DATABASE_URL`, `ORDERS_DATABASE_URI`, and `SESSION_REDIS_URL`. Credential-free internal HTTP and WebSocket service URLs are rewritten and stored as secrets. Other secret variables, including service URLs that contain credentials, remain user-supplied. Supported TLS and connection options are preserved; certificate verification mounts the CA bundle supplied through `dodeploy_database_ca_certificate`. File-based connections with unrecognized filenames or external datastore references require a user-supplied connection. Every translated file secret produces a deferred item because the application must support the environment variable.
- Postgres/MySQL Flexible Server resources reconcile admin login/database from datastore env + app DSNs, emit the database resource, use delegated subnet + private DNS with public access disabled. PostgreSQL sets `public_network_access_enabled = false`; AzureRM computes MySQL public access from its delegated subnet. Each database has a distinct administrator password; the first relational database uses `var.db_password`. Passwords are validated against Azure requirements. Production uses GP SKUs, ZoneRedundant HA, 30-day backups, geo-redundant backups, and prevent-destroy, and generated application connections use a separate restricted user that must be created manually.
- Redis disables non-SSL, requires TLS 1.2, and injects a `rediss://` DSN/access-key secret; Basic non-prod / Standard production. Production Redis uses a private endpoint and private DNS with public network access disabled. MongoDB/Cosmos and unsupported engines deferred with an actionable warning + TODO in `data.tf`.
- Images: local images, including images from loopback registries, use ACR + user-assigned identity/AcrPull. Unique existing repository names are preserved; colliding repositories are separated by service name, and generation rejects remaining collisions. Digest pins are preserved. Outputs include the registry login server and image addresses. Production emits deferred items for image publishing.
- Remote state: production uses the Azure backend with Microsoft Entra ID authentication. Azure Storage encrypts state at rest and blob leases provide locking; the storage account must be created and secured separately.
- Object storage: storage account (`Standard`/`LRS`) + one private blob container per node; no CDN resource. Azure Files is deferred; no file share resource. Key Vault stays recommendation-only (Container Apps secrets or Key Vault references require manual wiring). Public ingress warns that WAF/auth must be added.

### Address values and reference diagnostics

On AWS, GCP, and Azure, `host:port` values and comma- or semicolon-separated lists of these values are rewritten when they identify another service or a managed datastore. Unresolved internal addresses, unknown single-label hostnames, and loopback addresses such as `localhost`, `127.0.0.1`, and `::1` produce deferred items. Loopback addresses retain their original values because a service may intentionally connect to itself; replace them when they refer to another service. These checks inspect network addresses, so identity values such as `DB_USER` and `DB_NAME` do not produce reference warnings. Diagnostics identify the service and variable without printing secret values.

## Local registries and internal ports

AWS, GCP, and Azure use the same classification for local container registries. A registry on `localhost` or a `.localhost` subdomain, an IPv4 or IPv6 loopback address, or an unspecified address is mapped to the cloud provider's registry (AWS ECR or Azure Container Registry), or to a required image variable on GCP. Tags and digest pins are preserved. Published images in other registries remain direct references.

When an Azure service newly maps a loopback image, existing Azure Container Registry repository names are retained; the newly mapped image receives a different repository name if necessary. Push that image to the repository shown in `container_registry_images` before deploying.

On GCP and Azure, the first public TCP port remains the ingress target. If no public TCP port exists, a valid `PORT` environment variable selects the internal ingress port and health-check port. Otherwise the first declared TCP port is used. GCP falls back to 8080 when neither is available. Conflicting or invalid `PORT` values produce warnings. Review the Terraform plan when upgrading a service whose `PORT` differs from its previous internal port.

## Database version resolution

Datastore solution versions are normalized for provider resource fields (`data.tf`):

| Engine | Accepted parsed versions | Default when absent/invalid | Provider formatting |
| --- | --- | --- | --- |
| PostgreSQL | Major 10–17 for AWS/GCP; major 11–17 for Azure | `16` | AWS/Azure `"16"`; GCP `"POSTGRES_16"`. |
| MySQL | Families `5.7`, `8.0`, `8.4` | `8.0` | AWS `"8.0"`; GCP `"MYSQL_8_0"`; Azure maps `8.0` to `"8.0.21"`, otherwise family string. |

Version raw values must have a numeric prefix; known container suffix tags ending in `-alpine*`, `-bookworm`, `-bullseye`, `-trixie`, or `-oracle(linux)*` are accepted (`16.3-alpine3.20` → `16`). Unknown/pre-release/custom versions emit a warning and fall back to the default; review compatibility before applying. Redis version is not parameterized in rendered resources.

## External databases, brokers, and persistent workloads

On GCP and Azure, provision MongoDB separately before starting applications:

1. Create MongoDB Atlas, Firestore with MongoDB compatibility on GCP, Azure Cosmos DB for MongoDB, or a self-managed MongoDB server. Check that the chosen service supports the MongoDB features your application uses.
2. Create a restricted database user, enable TLS, and allow network access only from the application. For private databases, configure VPC peering or private endpoints. GCP Cloud Run uses private-range VPC egress; configure the necessary routes for private MongoDB addresses.
3. Migrate existing data and initialize the database.
4. Define the application's MongoDB connection as a single URL variable, such as `MONGO_URL: mongodb://reviews:27017/reviews`, where `reviews` is the Compose MongoDB service. DoDeploy generates a sensitive Terraform variable for this connection. Set that variable to the complete deployed connection string through `TF_VAR_<name>` or a secrets backend. If the application uses separate host and port variables, replace those values with the deployed host and port.

DoDeploy detects common broker images (RabbitMQ, Kafka, Redpanda, NATS, ActiveMQ, Mosquitto, and Pulsar) and search engine images (OpenSearch, Elasticsearch, Solr, Meilisearch, and Typesense). These services retain their generated container deployments, but each produces a deferred item because no persistent storage is configured. Use a managed or external service, or attach persistent storage manually, and update dependent applications. Explicitly stateful services produce similar instructions for each provider.

## Shared limitations and deferred work

- Datastore commands, entrypoints, custom builds, and initialization or configuration mounts are not transferred to managed services. Compose normalization reports each discarded setting as a warning and a deferred item. Initialize databases and run migrations before starting applications; see [Images, registries, and database initialization](generated-terraform.md#images-registries-and-database-initialization).
- Use `--strict-production` to fail generation checks when any warning or manual production requirement remains, including persistent application volumes, stateful workloads, and manual secret injection. Providers report additional requirements through `TODO(dodeploy)` comments or `Diagnostic::manual_requirement`; see [Reporting manual requirements from providers](generated-terraform.md#reporting-manual-requirements-from-providers).
- No renderer emits stateful VM/ASG/GCE/VMSS deployments, persistent volume mounts (EFS/Filestore/Azure Files), or automated image build/push pipelines; AWS, Azure, and GCP emit provider secrets and ECR/ACR/Artifact Registry image paths. Remaining pieces are diagnostics + TODOs reported in `deferred`.
- Some recommendations are intentionally ahead of renderer coverage: Cloud CDN/Azure CDN, Key Vault, shared-volume services, and application auth/WAF (warnings only). Do not treat a recommendation as proof a resource exists.
- Extra public ports: AWS can create multiple ALB routes for Fargate web services subject to host port limits (with `certificate_arn`, multiple routes listen HTTPS on each unique Compose host port); GCP/Azure expose only one public TCP target port and warn about the rest. UDP public ports are not exposed on Fargate ALB/Cloud Run/Container Apps.
- Duplicate Terraform labels are checked across compute, datastore, storage, and cross-category names after sanitization; collisions produce a render error (`duplicate_label_error`), suppress affected derived output, and generation writes nothing. Terraform-safe identifier fallback prefixes digit-leading labels and maps empty labels to `app`; GCP/Azure cloud resource names are provider-sanitized.
- Recommendation and renderer ordering is deterministic and byte-for-byte golden-tested; see [testing.md](testing.md).
