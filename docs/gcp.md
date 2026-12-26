# GCP deployments

Generate GCP Terraform with `--provider gcp`. The default budget is `balanced`; use `--budget production` for the production settings described below.

## Images

Published images, including Docker Hub images and digest pins, are used directly. A service with no image, a local-registry image, or a `build` definition combined with an image that has no explicit registry gets a required `<service>_image` Terraform variable and a `TODO(dodeploy)` item. If the original local image contains a digest, the variable must preserve that digest. Production generation warns about published images that use tags without digests.

When any service needs a published image, DoDeploy creates an Artifact Registry repository. The `artifact_registry_images` output gives each service a separate image path.

1. Initialize Terraform as described under [Remote state](#remote-state).
2. Create the registry: `terraform apply -target=google_artifact_registry_repository.dodeploy`. Terraform may still ask for other required input variables during this step.
3. Build and push each image to the corresponding path in `terraform output artifact_registry_images`.
4. Set each `TF_VAR_<service>_image` to the pushed image, preferably by digest.
5. Run `terraform plan`, review it, and apply the complete configuration.

## Background workers

By default, GCP workers and cron services are finite Cloud Run jobs. Generation reports a deferred item for each worker that does not specify its execution mode. To run a worker continuously, add a Compose label:

```yaml
services:
  worker:
    image: ghcr.io/example/worker:1
    labels:
      dodeploy.role: worker
      dodeploy.execution: continuous
```

In a JSON specification, set `"execution": "continuous"` on the worker. DoDeploy then creates a `google_cloud_run_v2_worker_pool`, which does not require the container to listen for HTTP requests. It runs one instance, or two with the production budget. Worker pools are a preview Cloud Run feature and require Google provider 6.37.0 or later within version 6. Worker pool health checks must be monitored separately.

For a finite task, set the label to `dodeploy.execution: one-shot` or the JSON field to `"execution": "one-shot"`, and configure how the job starts. Existing workers remain Cloud Run jobs unless you opt in. Switching an existing worker to continuous execution creates a worker pool and removes the previous job; review the Terraform plan before applying.

## Secrets and identity

Each Cloud Run service and job has its own service account. Secrets are stored in Secret Manager, and each service account can read only the secrets assigned to its service. Supply application secrets through the sensitive variables listed in `variables.tf`; DoDeploy does not copy secret values from the input into generated Terraform.

`*_FILE` variables pointing to `/run/secrets/` retain their names, and the secrets are mounted as files. Cloud Run mounts only one secret per directory. When several secrets share or nest directories, DoDeploy keeps as many original paths as possible, preferring files named in the command, entrypoint, or health check. Remaining conflicting secrets are mounted under `/run/dodeploy-secrets/<hash>/`, and the corresponding `*_FILE` variables are updated. A deferred item asks you to confirm that the application reads the updated path. If a secret path is invalid, the secret is injected under the base environment variable name and a deferred item is emitted.

## Databases and service discovery

Database URLs are resolved from the host in the original URL. When no URL is available, DoDeploy uses the corresponding host variable, a secret filename matching a datastore, or a single compatible dependency. External, ambiguous, or incompatible connections produce a separate sensitive Terraform variable and a deferred item. Supply the intended connection through that variable.

DoDeploy creates the databases and application users named by the datastore configuration or connection URLs. Invalid or reserved Cloud SQL names fail generation. In production, application users other than `postgres` or `root` have separate password variables. A new deployment with multiple Cloud SQL instances gives each instance a separate `<name>_admin_password` root password variable. Existing instances retain their previous root password variables during regeneration, including a shared `db_password` from earlier releases. Cloud SQL gives newly created built-in users broad privileges by default; reduce those privileges in the database after creation if the application needs restricted access. Run schema initialization and application migrations before sending traffic to the service.

`*_HOST`, `*_HOSTNAME`, and corresponding `*_PORT` variables are rewritten to managed database endpoints or Cloud Run services. Service URLs become HTTPS URLs, and WebSocket URLs become secure WebSocket URLs. Other protocols and mismatched ports produce deferred items. Cloud Run sets `PORT` automatically, so DoDeploy omits that environment variable and configures the container port instead. Services without a public TCP port use a valid `PORT` value for internal ingress; public TCP ports retain precedence.

Service addresses use Cloud Run's deterministic URLs, `https://<service>-<project-number>.<region>.run.app`, which avoids Terraform cycles between services that call each other. Internal calls use a private Cloud DNS zone for `run.app`, and callers receive `roles/run.invoker` on the internal services they reference or depend on. Calling applications must send a Google-signed identity token. The caller can obtain one from the metadata server:

```bash
curl -H "Metadata-Flavor: Google" \
  "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/identity?audience=https://SERVICE-PROJECT_NUMBER.REGION.run.app"
```

Cloud Run serves HTTPS and retains IAM authentication for all services. Grant `roles/run.invoker` to intended external callers. If a public application must accept anonymous requests, explicitly grant access after reviewing its application-level authentication.

## Datastores and production settings

All budgets enable daily Cloud SQL backups with point-in-time recovery for PostgreSQL or binary logging for MySQL. Cloud SQL and Memorystore use private networking. Cloud Storage buckets enforce public access prevention and uniform bucket-level access.

| Setting | Cheapest and balanced | Production |
| --- | --- | --- |
| Cloud Run services | Scale to zero; maximum 3 instances | Minimum 2, maximum 10 instances; deletion protection |
| Cloud SQL | `db-f1-micro`, zonal, 7 backups | `db-custom-2-7680`, regional HA, 30 backups, required TLS, deletion protection |
| Memorystore Redis | 1 GB, default Basic tier | 1 GB Standard HA, AUTH, TLS, RDB snapshots, deletion protection |
| Cloud Storage | Private buckets | Private buckets with versioning and deletion protection |
| Network | Private Google Access when service discovery needs it | Private Google Access and VPC flow logs |
| Terraform state | Local by default | Cloud Storage backend |

Production Redis clients must trust the Memorystore CA certificate mounted for each consumer. The generated `REDIS_<name>_CA_CERT_FILE` variable contains its path. PostgreSQL connections generated for production use `sslmode=require`; MySQL clients must also enable TLS because the server requires encrypted connections.

DoDeploy does not provision MongoDB on GCP. See [External databases, brokers, and persistent workloads](providers.md#external-databases-brokers-and-persistent-workloads) for connecting to an external MongoDB database.

## Remote state

Before initializing a production configuration, create a separate, globally unique Cloud Storage bucket:

```bash
gcloud storage buckets create gs://YOUR_STATE_BUCKET \
  --location=us-central1 \
  --uniform-bucket-level-access \
  --public-access-prevention
gcloud storage buckets update gs://YOUR_STATE_BUCKET --versioning
terraform init -backend-config="bucket=YOUR_STATE_BUCKET"
```

Cloud Storage encrypts stored state, and the GCS backend locks state during Terraform operations. Restrict access to this bucket because Terraform state contains secrets. Use a different backend prefix for each deployment of the same project name.

## Upgrading existing GCP deployments

Existing Terraform addresses and valid cloud resource names are preserved. Before applying regenerated configuration:

1. Take a Cloud SQL backup and export any Redis data you need to retain. Save a copy of the current Terraform state.
2. Generate the new configuration into a separate directory and carry over any manual changes.
3. For production, create the state bucket and run `terraform init -migrate-state -backend-config="bucket=YOUR_STATE_BUCKET"` from the directory containing the existing state.
4. Set the new image, secret, and database password variables. Existing non-production database passwords remain valid if they are non-empty; production requires 12 to 128 characters.
5. Grant the new per-service service accounts any additional permissions the application previously received through the default compute service account.
6. Run `terraform plan` and inspect every replacement or deletion before applying.

### Existing Cloud SQL databases and users

Version 0.5.0 managed the Cloud SQL instance itself. Current output also manages application databases with `google_sql_database` and non-default application users with `google_sql_user`. The built-in PostgreSQL `postgres` and MySQL `mysql` databases and default administrative users are not added as separate resources. Additional databases referenced by the application receive their own `google_sql_database` resources.

After initializing Terraform with the existing state, list the databases and users on each existing instance:

```bash
gcloud sql databases list --instance=db --project=PROJECT_ID
gcloud sql users list --instance=db --project=PROJECT_ID
terraform state list
```

Compare those names with each generated `google_sql_database` and `google_sql_user` in `data.tf`. Use the [persistent settings](persistent-settings.md) if the generated names need to match existing ones. For each existing object that is absent from Terraform state, import it. For a PostgreSQL instance named `db`, a database named `saas`, and a user named `saasadmin`:

```bash
terraform import google_sql_database.db projects/PROJECT_ID/instances/db/databases/saas
terraform import google_sql_user.db PROJECT_ID/db/saasadmin
```

For a MySQL user, include the host, which DoDeploy sets to `%`:

```bash
terraform import google_sql_database.db projects/PROJECT_ID/instances/db/databases/saas
terraform import google_sql_user.db 'PROJECT_ID/db/%/saasadmin'
```

Replace the Terraform labels, instance names, database names, and usernames with the values from your configuration. Importing changes Terraform state, so back it up first. Cloud SQL does not return existing user passwords during import. Set the generated user password variable to the password the application should use, and review the plan: applying can set that user's password to the supplied value. Coordinate any password change with the application.

If a database or user does not exist, skip its import and let Terraform create it. Then initialize the database schema, grant the application the required permissions, and verify connectivity. In either case, create a new saved plan before applying and check that existing databases and users are not deleted or replaced.

### Manual migrations

The following changes need manual migration:

- **Redis in production:** changing an existing Basic Redis instance to Standard HA, or enabling TLS, replaces the instance. The new configuration prevents destruction of production Redis. For a disposable cache, temporarily remove `prevent_destroy`, review the plan, and allow replacement. To retain data, export the old instance to Cloud Storage and create a separate Standard HA instance with a different name, AUTH, and TLS. Import the exported data into it. Remove the old Redis resource from Terraform state with `terraform state rm google_redis_instance.<label>`, change the generated Redis resource's `name` to the new instance name, and run `terraform import google_redis_instance.<label> projects/<project>/locations/<region>/instances/<new-name>`. Keep that name in subsequent configurations, review the plan, and delete the old instance only after applications work with the new one.
- **Cloud SQL upgrades:** enabling regional HA and TLS updates the existing instance but can interrupt connections. Update MySQL and other custom clients to use TLS before enabling production TLS enforcement. Changing the database tier also causes downtime during the restart.
- **Long names:** Cloud Run service names longer than 49 characters, job names longer than 63, Redis names longer than 40, and Cloud SQL names longer than 98 are shortened with a hash suffix. Previously these names exceeded GCP limits. If an affected resource nevertheless exists, back it up and migrate its data before accepting replacement. Colliding names now fail generation.
- **Local images:** services that specify both `build` and a local image now require a published image variable.

To intentionally destroy a production deployment, first remove the Terraform `lifecycle.prevent_destroy` settings and apply changes that disable the resources' deletion protection. Cloud SQL can retain deleted instance names for a period; restore or create the database under a different name if GCP rejects reuse.
