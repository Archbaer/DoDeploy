# Azure deployment and migration

This guide covers upgrading existing Azure deployments and completing the manual steps for a new Azure production deployment. See [providers.md](providers.md#azure-details-and-limits) for the generated resources.

## Before upgrading

1. Keep the previous generated Terraform and back up the Terraform state with `terraform state pull > state-backup.json`. Store this backup securely because state contains secrets.
2. Take database backups or snapshots and verify that you can restore them. Export Redis data if it must be retained.
3. Generate the new configuration into a separate directory and compare it with the previous configuration, including any manual edits.
4. Run `terraform plan -out=upgrade.tfplan` and inspect every replacement or deletion. Stop if the plan would destroy a resource whose data you need.
5. Apply only after reviewing the plan. Production PostgreSQL, MySQL, and Redis resources use `prevent_destroy = true`; keep that protection enabled while preparing a migration.

## Changes from 0.5.0

The runtime-topology release after 0.5.0 changed Azure resource names and moved databases into private networks. These changes remain in the current output because the new names are globally unique and the databases are private.

| Resource | 0.5.0 | Current output |
| --- | --- | --- |
| Resource group | `var.project_name` | `${local.name_prefix}-rg` |
| Virtual network | `${var.project_name}-vnet` | `${local.name_prefix}-vnet` |
| Container Apps subnet | `azurerm_subnet.main`, a /24 subnet | `azurerm_subnet.container_apps`, a /23 subnet |
| Container Apps environment | `${var.project_name}-env`, without VNet integration | `${local.name_prefix}-aca-env`, connected to the VNet |
| Container App | Service label | Project prefix and service label |
| PostgreSQL and MySQL | `<project>-<database>`, without generated private networking | `<project>-<environment>-<database>-<random suffix>`, delegated subnet, private DNS, public access disabled |
| Redis | `<project>-<cache>` | `<project>-<environment>-<cache>-<random suffix>` |

Moving Terraform state cannot rename these Azure resources or move a VNet-integrated database in place. Use a parallel migration:

1. Prefer a separate Terraform state and a distinct project name for the new deployment. If you reuse the existing state, remove the old stateful resources from that state only after recording their Azure resource IDs and confirming backups; `terraform state rm` leaves the cloud resources in place but stops Terraform from managing them. Keep the removed resources recorded so they can be imported or cleaned up later.
2. Create the new network and databases with targeted applies, for example `terraform apply -target=azurerm_postgresql_flexible_server.db`. Review each targeted plan.
3. Restore the database data into the new private servers through a host connected to the new VNet, such as a bastion or a VPN. Run application schema migrations.
4. Push images, deploy the applications, verify them, and switch traffic.
5. Delete the old resources only after the rollback period ends.

## Upgrading from the runtime-topology release

### Preserve the existing environment name

Production generation now defaults `environment` to `prod`. Existing production deployments that used the previous default must continue to pass the old value:

```bash
terraform plan -var environment=dev
```

Store that value in your existing variable file as well, or save `"environment": "dev"` in [persistent upgrade settings](persistent-settings.md). Changing `environment` replaces the resource group, databases, caches, and other named resources. Other budgets still default to `dev`.

### Preserve an existing Container Apps environment

New deployments use a workload-profiles environment with the Consumption profile and a subnet delegated to `Microsoft.App/environments`. Production also enables zone redundancy. Switching an existing Consumption-only environment replaces the environment and its Container Apps.

To keep an existing Consumption-only environment, set:

```bash
terraform plan -var azure_legacy_container_apps=true
```

You can also save `"azureLegacyContainerApps": true` in [persistent upgrade settings](persistent-settings.md). This keeps the subnet undelegated and disables zone redundancy. To adopt the new environment, create a parallel deployment or schedule downtime, rebuild the Container Apps, and update any custom domains or DNS records.

### Names and images

Short service and datastore names are unchanged. Container App service labels longer than 21 characters, and datastore labels longer than 24 characters, now receive a hash suffix. These renamed resources are replaced by Terraform. For a database or cache, migrate its data as described above. To retain an existing name temporarily, edit the generated resource's `name` attribute back to the previous value and, for a Container App, update every generated address that refers to that app.

ACR repositories that were already unique retain their previous names. When several services previously mapped to the same repository, the conflicting services receive separate repositories. Push images to the addresses listed in the `container_registry_images` output.

### Database credentials

In a new deployment, a single PostgreSQL or MySQL datastore uses `var.db_password` for its administrator. When a new deployment starts with multiple relational databases, each has its own `<database>_admin_password` variable. Existing deployments retain their recorded password variables across regeneration; see [Deployment metadata and stable passwords](generated-terraform.md#deployment-metadata-and-stable-passwords). Supply distinct passwords for all databases. Changing an administrator password updates the existing server in place; update any manually supplied connection strings at the same time.

Production applications receive generated connections for a restricted user, `dodeploy_app` (or `dodeploy_application` if the administrator already uses that name). The existing administrator login is preserved so the database server is not replaced. Create the restricted user before deploying the updated applications. Non-production applications retain the previous administrator connection for compatibility.

### Redis and remote state

Production Redis keeps the Standard SKU and its existing resource address. The upgrade adds a private endpoint and private DNS and disables public access. Clients outside the VNet, including local administration tools, need VNet connectivity afterward. Redis data remains in the same cache.

Production remote state now uses Microsoft Entra ID authentication. Grant the deployment identity **Storage Blob Data Contributor** on the existing state storage account or container, then run `terraform init -reconfigure` with the same backend location. Reconfiguring to the same location keeps the existing state.

## Production deployment

### Remote state

Create a dedicated storage account and private blob container before initializing Terraform. Azure Storage encrypts data at rest, and the Azure backend uses blob leases to lock state. Disable public blob access, require HTTPS and TLS 1.2 or later, disable shared-key access, and enable blob versioning and soft delete. Restrict network access to the storage account.

```hcl
# backend.hcl
resource_group_name  = "dodeploy-state"
storage_account_name = "exampletfstate"
container_name       = "tfstate"
key                  = "myapp.prod.tfstate"
```

```bash
terraform init -backend-config=backend.hcl
```

### Staged deployment and database users

Database passwords must be 8–128 characters and include at least three of these categories: lowercase letters, uppercase letters, digits, and special characters.

1. Create the registry and databases:

   ```bash
   terraform apply \
     -target=azurerm_container_registry.main \
     -target=azurerm_postgresql_flexible_server_database.db
   ```

   Adjust the targets to the resources in your output. Omit the registry target if the project has no local images.

2. Read the registry's `login_server` with `terraform state show azurerm_container_registry.main`, then build and push each image to the repository named in the Container App's `image` attribute. Terraform also exposes `container_registry_login_server` and `container_registry_images` as outputs.

3. Connect to each private database as its administrator through the VNet and create the application user. Run schema migrations as an administrator or a separate migration user.

   PostgreSQL, connected to the application database:

   ```sql
   CREATE ROLE dodeploy_app LOGIN PASSWORD '<application password>';
   GRANT CONNECT ON DATABASE "app" TO dodeploy_app;
   GRANT USAGE ON SCHEMA public TO dodeploy_app;
   GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO dodeploy_app;
   GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO dodeploy_app;
   ALTER DEFAULT PRIVILEGES IN SCHEMA public
     GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO dodeploy_app;
   ALTER DEFAULT PRIVILEGES IN SCHEMA public
     GRANT USAGE, SELECT ON SEQUENCES TO dodeploy_app;
   ```

   Run the default-privilege statements for each role that creates future tables.

   MySQL:

   ```sql
   CREATE USER 'dodeploy_app'@'%' IDENTIFIED BY '<application password>' REQUIRE SSL;
   GRANT SELECT, INSERT, UPDATE, DELETE ON `app`.* TO 'dodeploy_app'@'%';
   ```

4. Run a full `terraform plan`, review it, and run `terraform apply`.

Azure Container Apps terminate TLS and the generated ingress disables insecure connections. Production runs at least two replicas of public services, internal web services, and workers. Cron services retain one replica to avoid duplicate scheduled work. If another worker must run as a singleton, adjust its `min_replicas` manually after reviewing the availability impact.

### File-based secrets

If a service defines both a file secret and its direct environment variable, Azure keeps the first file secret and emits a deferred item reporting the conflict. Remove one definition before deploying.

The AzureRM 4 provider cannot map individual secrets to arbitrary file names in a secret volume. DoDeploy therefore injects each translated secret as an environment variable and emits a `TODO(dodeploy)` item. Confirm that the application reads that variable. If it requires the original file, adapt the application entrypoint or add secret-file mounting through a supported deployment mechanism before removing the item.

### External MongoDB

DoDeploy does not provision MongoDB on Azure. Create Azure Cosmos DB for MongoDB or another MongoDB-compatible service, configure private network access and TLS, and supply the connection string through the generated sensitive Terraform variable. See [External databases, brokers, and persistent workloads](providers.md#external-databases-brokers-and-persistent-workloads).
