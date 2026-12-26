# AWS deployment and migration

This page describes AWS-specific behavior. See [providers.md](providers.md) for the mapping of all providers.

## Images

Published images, including Docker Hub images such as `bitnami/nginx:1.27`, are used directly. DoDeploy creates an ECR repository when a service has no image, has a build context, uses the `:local` tag, or uses a local registry (localhost, a loopback address, or an unspecified address). An image in an explicit external registry is still used directly when the service also has a build context. Digest pins are preserved, and changing an image reference produces a warning.

Deploy local images in stages:

1. Create the repositories with a targeted apply, for example `terraform apply -target=aws_ecr_repository.api`. Repeat `-target` for each repository.
2. Read the repository URL with `terraform output ecr_api_repository_url`, then build and push the image.
3. Complete the database initialization below and run `terraform apply` for the complete configuration.

EC2 instances that use private ECR images receive an instance profile limited to the required repositories. User data logs in to ECR before starting the containers. The EC2 security group receives the network rules needed by the services running on that instance.

## Connections and secrets

For `DATABASE_DSN`, `REDIS_DSN`, `DATABASE_URL`, `DATABASE_URI`, `DB_URL`, `DB_URI`, `DB_DSN`, `REDIS_URL`, and `REDIS_URI`, including prefixed forms such as `ORDERS_DATABASE_URL`, `ORDERS_DATABASE_URI`, and `SESSION_REDIS_URL`, DoDeploy selects the datastore named by the original connection URL. If there is no original URL, it uses a matching host variable, then the service's dependencies, then the only compatible datastore. If the connection is external, ambiguous, or incompatible, generation emits a deferred item and a sensitive Terraform variable for the complete connection string. Supply that variable before applying.

Every environment variable containing a URL to a managed PostgreSQL, MySQL, Redis, or DocumentDB datastore uses the same connection synthesis, regardless of the variable name. Fargate stores the generated authenticated connection in Secrets Manager. If the value contains multiple URLs or cannot be synthesized, generation emits a deferred item and requests a user-supplied secret. EC2 and App Runner omit these connections and report that manual injection is required.

`*_HOST`, `*_HOSTNAME`, and `PGHOST` values that name a datastore or another service are rewritten to the managed endpoint or Cloud Map name. Matching `*_PORT` variables are adjusted as well. A standalone database or Redis port is paired with the corresponding connection URL first. Ports for external connections retain their original values. If the target is unclear, the original port is retained and generation emits a deferred item. These references also create the corresponding security group ingress rules.

Credential-free HTTP and WebSocket URLs to another service are rewritten even when their variable name classifies them as secrets, and the rewritten value remains in Secrets Manager. URLs containing credentials or unrecognized query parameters require a user-supplied secret.

### Service discovery and runtime connectivity

Service discovery is enabled when a conventional host variable or a `host:port` value refers to another compute service. Cloud Map names longer than 63 characters are shortened and given a stable hash; shorter names remain unchanged. Generation fails if two services produce the same discovery name.

- Fargate services use Cloud Map names.
- When multiple services run on EC2, their containers join a user-defined Docker network named `dodeploy` and resolve each other through network aliases.
- Connections to App Runner services use the destination's HTTPS service URL. App Runner services that connect to Fargate services, managed datastores, or external databases and brokers receive a VPC connector in the private subnets. If App Runner services call each other in a cycle, one connection uses a required Terraform variable named `dodeploy_apprunner_<service>_host`. Deploy the destination first with a targeted apply, read its service URL, and set that variable to the hostname without a scheme or port.

Connections that cannot be established automatically, such as a Fargate service calling an EC2 service, produce deferred items.

### TLS and connection options

Generated AWS and Azure database connections preserve supported connection options, including `sslmode`, `application_name`, and connection timeouts. If an option is unsupported, overrides the connection target, or may contain credentials, generation requests a user-supplied connection secret. A requested TLS mode weaker than `require` is raised to `require`, with a warning.

When a connection requests certificate verification, set the Terraform variable `dodeploy_database_ca_certificate` to the provider's PEM CA bundle. For AWS, download the [Amazon RDS certificate bundle](https://docs.aws.amazon.com/AmazonRDS/latest/UserGuide/UsingWithRDS.SSL.html). Fargate runs an initialization container from the application's image to write this bundle to `/run/dodeploy-ca/ca.pem`, and also provides it in `DODEPLOY_DATABASE_CA_CERT`. The initialization container requires `/bin/sh` and permission to write to the mounted directory. For images without a shell, or images running as a non-root user, bake the CA certificate into the image and specify its path with `sslrootcert`, or supply a complete connection string. The initialization container still runs whenever certificate verification is requested; in that case, adapt the generated task definition.

Azure uses a similar initialization container to write the bundle to `/run/dodeploy-ca/ca.pem` and provides the certificate and its path in environment variables. Supply the current root certificates listed in the Azure Database documentation.

### External databases and brokers

When an AWS service refers to an external database, Redis server, or message broker, generation adds egress rules limited to that service and destination port. Set `dodeploy_external_egress_cidrs` to the destination CIDRs, using the `service|host|port` keys named in the deferred items:

```hcl
dodeploy_external_egress_cidrs = {
  "payments-api|payments.example.com|15432" = ["203.0.113.10/32"]
}
```

The default map is empty, so these connections remain blocked until destination ranges are supplied. TCP port 443 is already allowed for outbound traffic.

### File-based connection secrets

A file-based connection secret is synthesized when its filename is a conventional name such as `database_dsn` or `redis_dsn`, or names the datastore itself, such as `ordersdb` or `ordersdb_dsn`. An explicit database host variable can also identify the target. If the service names an external datastore of the same type, or the filename does not identify the target, supply the complete connection through the generated sensitive variable.

Each Fargate and App Runner file secret (`*_FILE=/run/secrets/...`) is translated into an environment variable and produces a deferred item. Confirm that the application reads the environment variable, or mount the secret file manually. EC2 mounts each valid file secret read-only at its original path and retains the `*_FILE` variable. Invalid or conflicting EC2 paths fall back to environment variables with a deferred item. Defining both a file secret and its direct environment variable is a generation error.

Distinct secrets receive distinct Terraform variables. When two service and secret names normalize to the same variable name, the later one receives a numeric suffix and a warning.

ECS services wait for the datastores, secret versions, and network rules they use. Terraform does not run database migrations; initialize schemas and create application users before starting the services.

### EC2 and App Runner secrets

EC2 and App Runner store application secrets in AWS Secrets Manager. Supply secret values through the sensitive variables in `variables.tf`; generated database and Redis connections are derived from the corresponding datastores.

- **EC2:** The instance retrieves secrets during startup and passes environment secrets to Docker without placing their values in user data or command-line arguments. File secrets are stored under `/var/lib/dodeploy-secrets/`, in directories accessible only to root on the host, and mounted into the corresponding container. If a secret cannot be retrieved, startup stops before launching that container. The instance role can read only the secrets assigned to EC2 services. All containers on the shared EC2 instance should be treated as sharing that host's trust boundary; use separate deployments for mutually untrusted services. Existing ECR instance profiles are reused.
- **App Runner:** Each service receives `runtime_environment_secrets` and its own instance role, which can read only that service's secrets.

Secret names must begin with an ASCII letter or underscore and contain only ASCII letters, digits, underscores, dots, or hyphens. Other names remain deferred for manual injection.

EC2 reads secrets only when its user data runs. Changing a secret value alone does not update a running EC2 container; replace the instance or refresh the container and its secrets manually. Review the Terraform plan when upgrading an existing EC2 deployment, because enabling secret injection changes its user data.

## Database credentials and validation

RDS master usernames must contain 1–16 ASCII letters, digits, or underscores and start with a letter. PostgreSQL database names allow up to 63 characters and MySQL database names up to 64, with the same character rules. Reserved names are rejected. Invalid values stop generation before files are written.

RDS and DocumentDB passwords must be printable ASCII and cannot contain `/`, `"`, or `@`. Length limits are 8–128 characters for PostgreSQL, 8–41 for MySQL, and 8–100 for DocumentDB.

In a new deployment, a single database uses `db_password`, and a single Redis datastore uses `redis_password`. If the deployment starts with multiple databases or caches, each database uses `<name>_admin_password` and each Redis datastore uses `<name>_redis_password`. The output manifest preserves these assignments across regeneration. Every datastore must have a distinct password. See [Deployment metadata and stable passwords](generated-terraform.md#deployment-metadata-and-stable-passwords).

When a Fargate service defines separate database username and password variables, such as `DB_USER` and `DB_PASSWORD` with `DB_HOST`, or `PGUSER` and `PGPASSWORD` with `PGHOST`, DoDeploy sets both to the restricted application user and stores the generated password in Secrets Manager. If the pair is incomplete, ambiguous, or used on EC2 or App Runner, generation emits a deferred item describing the required credentials. Credentials for external databases remain unchanged.

Fargate, EC2, and App Runner applications connect to PostgreSQL and MySQL as `dodeploy_app` (or `dodeploy_app2`, and so on, if the administrator already uses that name). Terraform generates a separate password for each database. To create the user before starting applications:

1. Apply the database resources with targeted `-target` arguments, including `aws_db_instance.<label>` and `random_password.app_<label>`.
2. Read the credentials from the sensitive outputs `db_<label>_application_username` and `db_<label>_application_password`. Terraform output names containing hyphens can be quoted, for example `terraform output -raw 'db_orders-db_application_password'`.
3. Connect to the private database from within the VPC as the administrator. Initialize the schema, create the application user with that password, and grant only the required permissions on the application database and its tables and sequences.
4. Apply the remaining configuration.

Targeted applies are intended for this initial setup. Review a full plan before the final apply.

## Production settings

Generate with `--budget production` to enable the following:

- `environment` defaults to `prod`; other budgets default to `dev`.
- Public Fargate services require `certificate_arn`, an ACM certificate ARN, and serve HTTPS. Production generation rejects EC2 services that publish ports directly because EC2 does not terminate HTTPS. App Runner provides HTTPS on its default URL.
- Fargate services run two tasks. Cron services run one task to avoid duplicate scheduled jobs. App Runner keeps at least two instances. Production EC2 produces a deferred item because it runs on a single instance.
- One NAT gateway is created in each availability zone. Set `nat_gateway_per_az = false` to reduce cost by sharing one gateway.
- CloudWatch alarms require `alarm_email`. Confirm the SNS subscription email after applying. Alarms are generated only for production.
- RDS and DocumentDB use 30-day backups and deletion protection. RDS instances, DocumentDB clusters, and Redis replication groups also use Terraform `prevent_destroy`; see [production deletion protection](#production-deletion-protection). RDS uses Multi-AZ, and DocumentDB adds a replica in the second availability zone.
- The S3 backend sets `encrypt = true`. Enable locking when initializing:
  - Terraform 1.10 or later: `terraform init -backend-config="bucket=<bucket>" -backend-config="key=<key>" -backend-config="region=<region>" -backend-config="use_lockfile=true"`
  - Terraform 1.9: create a DynamoDB table with a string partition key named `LockID`, and pass `-backend-config="dynamodb_table=<lock-table>"` with the other backend settings.

RDS and DocumentDB storage encryption is enabled for every budget, using the AWS managed key. RDS and DocumentDB take final snapshots when deleted. CloudWatch logs are retained for 7 days with `cheapest`, 14 days with `balanced`, and 30 days with `production`.

Resource names and the Cloud Map namespace derive from `var.project_name`, normalized to lowercase letters, digits, and hyphens. Changing `project_name` or `environment` can rename or replace existing resources.

## Upgrading an existing AWS deployment

Back up every database and cache, and back up Terraform state, before upgrading. Generate into a new directory and compare it with the existing configuration. Enable deletion protection on existing production databases. Always review `terraform plan`, and stop if it replaces or destroys a stateful resource unexpectedly.

### From 0.5.0

Version 0.5.0 named databases and caches after the service, for example RDS `identifier = "db"`, and did not necessarily set an initial database name. Current output uses names of the form `<project>-<environment>-<service>`. The RDS master username and initial database name cannot be changed in place. Enabling encryption on an existing unencrypted RDS instance or DocumentDB cluster also requires replacement.

To keep an existing RDS instance temporarily, save the existing values in [persistent upgrade settings](persistent-settings.md):

- Set `identifier` and `username` to the existing values.
- Set `db_name` to the existing database name, or remove `db_name` if the instance has none. Update the generated application connection strings to use the database that actually exists.
- Preserve the existing subnet group names (`name_prefix` for the RDS subnet group in 0.5.0) and other renamed resources as needed.
- If the existing instance is unencrypted and must remain in place until a planned migration, temporarily set `storage_encrypted = false`.

For a permanent migration to encrypted storage, take a snapshot, copy it with encryption enabled, and restore the encrypted copy into a new database. Alternatively, create the new infrastructure in a separate state and transfer the data with a database dump or AWS Database Migration Service. Update the application endpoints, verify the data, and remove the old database only after the cutover. If you create the restored database outside Terraform, import it with `terraform import aws_db_instance.<label> <identifier>` and reconcile its configuration with the generated file.

DocumentDB requires the same snapshot-copy process to enable encryption.

Version 0.5.0 created Redis as `aws_elasticache_cluster`. Current output creates `aws_elasticache_replication_group` with TLS, encryption at rest, and an authentication token. These are different resource types, and moving Terraform state does not convert the AWS resource. Create the new replication group separately, restore a compatible snapshot or allow the cache to refill, update clients to use `rediss://` with authentication, and then remove the old cluster. If the new replication group was created outside the current state, import it with `terraform import aws_elasticache_replication_group.<label> <replication-group-id>`. Remove the old cluster from state with `terraform state rm aws_elasticache_cluster.<label>` only after deciding how to delete or retain that cluster.

### Production deletion protection

Production output sets `lifecycle.prevent_destroy = true` on `aws_db_instance`, `aws_docdb_cluster`, and `aws_elasticache_replication_group`. This adds Terraform protection to the existing cloud-side deletion protection on RDS and DocumentDB. Applying the additional lifecycle setting to an unchanged resource does not replace it.

Complete any required encryption, identifier, or username migration planning before upgrading. If the first upgrade plan must replace one of these resources, prefer restoring or migrating the data to a separate resource. To intentionally replace or remove a protected resource:

1. Back up the data and Terraform state.
2. Keep the resource in the input and set its `prevent_destroy` to `false` under `resources` in [persistent settings](persistent-settings.md). For RDS or DocumentDB, also set `deletion_protection` to `false`. Regenerate and review the plan.
3. If cloud-side deletion protection must be disabled, apply that change while retaining the resource.
4. Perform the replacement or remove the resource from the input. When removing it, also remove its entries from the settings file. If Terraform still blocks removal, retain the resource in state without destroying it by using a custom `removed` block with `lifecycle { destroy = false }`.
5. Restore protection for any replacement production resource by removing the temporary override and regenerating.

### From later unreleased configurations

- Production configurations previously defaulted `environment` to `dev`. To preserve existing names, set `"environment": "dev"` in [persistent upgrade settings](persistent-settings.md), or pass `environment = "dev"` to Terraform. Otherwise, plan a migration to the new `prod` names.
- Applications previously connected as the database administrator. Create the restricted application users before applying the new connection strings.
- Multiple datastores previously shared passwords. Keep the existing password for the first database and first Redis datastore, and supply distinct passwords for the others.
- Security group rules previously used `aws_security_group_rule.ingress_<index>`. They now use `aws_security_group_rule.ingress["<source>|<destination>|<port>"]`. Generated `moved` blocks migrate the previous addresses automatically. Check the plan if you had changed the input or the rules since the previous deployment.
- Published Docker Hub images with a namespace previously created ECR repositories. Those repositories are no longer generated for such images. If you need to retain a repository and its images, add it back to the configuration or remove it from state with `terraform state rm aws_ecr_repository.<label>` before applying.
- CloudWatch log retention deletes logs older than the configured period. Export logs you need to keep before applying.
- Non-production configurations no longer create CloudWatch alarms or SNS alerts.
