# Upgrading from 0.5.0 to 0.6.0

DoDeploy 0.6.0 changes generated infrastructure and protects existing output files. **Do not apply regenerated Terraform directly to an existing deployment.** Several changes can replace databases, caches, networks, or storage. Generate into a separate directory, compare the files, take backups, and review a saved Terraform plan before applying anything.

## Prepare the upgrade

1. Commit or copy the existing Terraform configuration, including manual edits, `.terraform.lock.hcl`, variable files, and backend configuration.
2. Back up Terraform state securely. For local state, run `terraform state pull > state-backup.json` in the existing deployment directory and restrict access to the backup because state can contain secrets. For remote state, retain a recoverable version from the backend.
3. Take and verify backups of every database, cache, and storage bucket. AWS RDS and DocumentDB snapshots, Azure database backups, and Redis snapshots or exports should be restorable before you continue.
4. Record the current Terraform addresses with `terraform state list`.
5. Generate the new configuration into an empty directory using the same provider and budget:

   ```bash
   dodeploy generate docker-compose.yaml --provider aws --budget production --no-interview --out dodeploy-infra-0.6.0
   dodeploy generate docker-compose.yaml --provider aws --budget production --no-interview --preview --strict-production
   ```

6. Compare the old and new files and merge manual changes. Preserve existing identifiers and network settings where the provider allows it. Any customization must be preserved again during later regeneration.
7. Plan against the **existing state and backend**. If the new configuration adds a remote backend, migrate the existing state deliberately with `terraform init -migrate-state`; do not initialize an empty state and apply it over existing infrastructure.

   ```bash
   terraform init -backend-config=backend.hcl
   terraform validate
   terraform plan -out=upgrade.tfplan
   terraform show upgrade.tfplan
   ```

   Omit `-backend-config` only when continuing to use local state. Stop if the plan deletes or replaces a stateful resource unless you have prepared and tested the corresponding data migration.

## Changes to stateful resources

| Provider | Change since 0.5.0 | Action |
| --- | --- | --- |
| AWS RDS | The instance identifier now includes the project and environment. The username and initial `db_name` can come from Compose. Changing the initial database name or master username requires replacement. | Preserve the existing `identifier`, `username`, and initial `db_name` in the generated configuration if they match the deployed instance, or restore a snapshot into a new instance. If the old instance had no initial database, omit `db_name` to preserve that setting and create any required database through SQL. |
| AWS Redis | `aws_elasticache_cluster.<label>` is replaced by `aws_elasticache_replication_group.<label>`, with TLS and authentication. | Migrate cache data as described below. |
| AWS S3 | Bucket names include a random suffix. | Preserve the existing bucket name and manage the existing bucket deliberately; a renamed bucket creates a new bucket and requires copying objects. |
| AWS subnet groups | Subnet groups now use scoped names. | Check the plan for replacement of subnet groups and dependent resources. |
| Azure | Resource groups, virtual networks, subnets, Container Apps environments, databases, and caches use new names. Databases use delegated subnets and private DNS. | Prefer a separate deployment and migrate data. Renaming an Azure resource group or database server replaces it. |
| GCP | The standard database and cache addresses are unchanged from 0.5.0. | Still review the complete plan for changes to each resource. |

If a later 0.6.0 configuration enables encryption on an existing unencrypted AWS database, plan a separate migration: create a snapshot, copy it with encryption, restore the encrypted copy, and switch the application to the restored database.

## AWS Redis migration

A Terraform `moved` block cannot convert an ElastiCache cluster into a replication group. Importing the old cluster also does not add the new TLS, authentication, or topology settings.

To retain the old cache while creating and testing the new one:

1. Export or back up the existing Redis data. If the cache is disposable, confirm that the application can rebuild it.
2. Add a custom file, such as `migration.tf`, to the new configuration:

   ```hcl
   removed {
     from = aws_elasticache_cluster.cache

     lifecycle {
       destroy = false
     }
   }
   ```

   Replace `cache` with each actual cache label. This removes the old cluster from Terraform management without deleting the cloud resource. Keep a record of every retained resource.
3. If restoring data into the new replication group, create a compatible ElastiCache snapshot and configure `snapshot_name` on `aws_elasticache_replication_group.<label>` before creating it. Check AWS compatibility requirements for restoring into a TLS-enabled replication group.
4. Review the plan. It should create the new replication group and forget the old cluster without destroying it.
5. Apply during a maintenance window, update applications to use the new TLS endpoint, and verify the data.
6. Delete the old cache manually only after verification and after retaining any required backup.

If an operator has already converted an existing Redis cluster into a compatible replication group outside Terraform, import that replication group instead:

```bash
terraform import aws_elasticache_replication_group.cache existing-replication-group-id
terraform plan
```

Remove the old cluster from state with the `removed` block above before importing. Review the resulting plan; importing does not itself migrate data.

## Azure migration

Because the Azure resource group itself is renamed, deploy the new configuration as a separate environment with separate Terraform state. Restore or copy databases using Azure-supported backup, restore, or database migration tools, and migrate Redis data if needed. Test private DNS and connectivity from the new Container Apps environment, stop writes to the old deployment, perform the final data copy, and switch traffic.

If you preserve the old Azure resource group, network, and server settings in the new configuration, the former subnet address can be mapped with:

```hcl
moved {
  from = azurerm_subnet.main
  to   = azurerm_subnet.container_apps
}
```

This only changes the Terraform address. The old and new subnets have different names and address ranges, so also preserve the old subnet's physical settings if you intend to retain it. Check the plan for replacements.

## Adopt the new output manifest

DoDeploy 0.6.0 writes `.dodeploy-manifest.json` alongside generated Terraform. Commit this manifest with the generated files.

- If every existing file is identical to the newly generated file, regeneration adopts those files and creates the manifest.
- If an existing file differs and there is no manifest, generation stops without changing the directory. Review the differences and merge manual changes. Use `--force` only when you intend to overwrite those files.
- If an older directory contains a DoDeploy file that the new configuration no longer generates, such as `ec2.tf` or `apprunner.tf`, generation stops. Review and move that file out of the directory before retrying. DoDeploy does not automatically delete untracked legacy files.
- After adoption, regeneration updates unchanged generated files and removes obsolete generated files. It refuses to overwrite or remove modified files unless `--force` is supplied.

## Other behavior changes

- Discarded datastore commands, entrypoints, and configuration or initialization mounts now produce warnings and deferred items.
- `--fail-on-deferred` also fails for these explicit manual requirements.
- `--strict-production` fails when any deferred item, warning, or shared production requirement remains.
- Generated configurations expose container registry URLs through `dodeploy_container_registries` or existing provider-specific outputs.

## Database initialization and deployment order

Managed databases do not run Compose initialization mounts or custom datastore commands.

1. Initialize Terraform and create the required infrastructure in stages. For image registries, first create the registries:

   ```bash
   terraform apply -target=aws_ecr_repository.api
   terraform output
   ```

   Include a `-target` argument for every registry, or use `azurerm_container_registry.main` on Azure. Targeted applies are intended only for this initial stage.
2. Build each image with its original Dockerfile, target, and build arguments, then push it to the registry.
3. Create databases and networking before starting applications. You can target the database resources in the same way, then run schema initialization and application migrations through a private connection, such as a bastion host or a one-off task inside the network. Restore existing data when migrating.
4. Configure equivalent database parameters and Redis eviction or persistence settings using the cloud provider's parameter or configuration resources.
5. Run a full `terraform plan`, review it, and run `terraform apply` to deploy the applications. Verify application health and database access.

Keep the previous backups and configuration until the upgraded deployment has been verified. Rolling back Terraform files alone does not restore deleted cloud data.
