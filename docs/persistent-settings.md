# Persistent upgrade settings

Use `.dodeploy-settings.json` to preserve existing infrastructure settings whenever DoDeploy regenerates Terraform. DoDeploy automatically reads this file from the output directory. Commit it alongside the generated Terraform and `.dodeploy-manifest.json`.

To start with a settings file stored elsewhere:

```bash
dodeploy generate docker-compose.yaml --provider aws --budget production --no-interview \
  --out dodeploy-infra-0.6.0 --previous-out dodeploy-infra \
  --settings upgrade-settings.json --preview

dodeploy generate docker-compose.yaml --provider aws --budget production --no-interview \
  --out dodeploy-infra-0.6.0 --previous-out dodeploy-infra \
  --settings upgrade-settings.json
```

The preview writes nothing. A successful write copies the settings into the destination directory, and later generations load that copy automatically. `--previous-out` also copies the previous deployment's settings when the destination has none. MCP accepts the same path as `settings`.

If both the destination and an explicit settings file exist, their contents must be identical. Edit the destination's `.dodeploy-settings.json` to change saved settings. The settings file belongs to the user and is preserved during regeneration.

## Examples

AWS:

```json
{
  "provider": "aws",
  "region": "eu-west-1",
  "environment": "dev",
  "databases": {
    "db": {
      "username": "legacyuser",
      "database": "legacydb"
    }
  },
  "resources": {
    "aws_db_instance.db": {
      "identifier": "db",
      "storage_encrypted": false
    },
    "aws_db_subnet_group.main": {
      "name_prefix": "db-"
    }
  },
  "backend": {
    "type": "s3",
    "config": {
      "bucket": "existing-state",
      "key": "demo/terraform.tfstate",
      "region": "eu-west-1",
      "encrypt": true,
      "dynamodb_table": "existing-locks"
    }
  }
}
```

The disabled encryption setting is temporary. DoDeploy reports it as a deferred item until you migrate to encrypted storage and remove it. See [AWS upgrades](aws.md#upgrading-an-existing-aws-deployment).

GCP:

```json
{
  "provider": "gcp",
  "region": "europe-west1",
  "databases": {
    "db": {
      "username": "legacyuser",
      "database": "legacydb"
    }
  },
  "resources": {
    "google_sql_database_instance.db": {
      "name": "db"
    }
  },
  "backend": {
    "type": "gcs",
    "config": {
      "bucket": "existing-state",
      "prefix": "demo"
    }
  }
}
```

Azure:

```json
{
  "provider": "azure",
  "region": "westeurope",
  "environment": "dev",
  "azureLegacyContainerApps": true,
  "resources": {
    "azurerm_resource_group.main": {
      "name": "existing-resource-group"
    },
    "azurerm_postgresql_flexible_server.db": {
      "name": "existing-database"
    }
  },
  "backend": {
    "type": "azurerm",
    "config": {
      "resource_group_name": "state",
      "storage_account_name": "existingstate",
      "container_name": "tfstate",
      "key": "demo.tfstate",
      "use_azuread_auth": true
    }
  }
}
```

To retain local Terraform state, including for a production deployment, set `"backend": { "type": "local" }`. An optional `config.path` selects the state file.

## Fields

| Field | Meaning |
| --- | --- |
| `provider` | Required: `aws`, `gcp`, or `azure`. Must match the provider being generated. |
| `region` | Region used for every regeneration. Overrides the input's region. An explicit `--region` (MCP: `region`) overrides this value for that generation. |
| `environment` | Default for the AWS or Azure `environment` Terraform variable, such as `dev` or `prod`. |
| `azureLegacyContainerApps` | Default for Azure's `azure_legacy_container_apps` variable. Set to `true` to retain a Consumption-only Container Apps environment. |
| `databases` | Maps a PostgreSQL or MySQL datastore's input name to `username` and/or `database`. Updates the datastore and recognized application connection URLs and user/database environment variables. |
| `resources` | Maps a generated Terraform resource address to the supported attributes listed below. Values are literal strings or booleans. Setting a supported text attribute to `null` removes it. |
| `passwordVariables` | Maps a datastore's input name to its Terraform password variable. Usually unnecessary because the manifest preserves these mappings. Changing a mapping reports a deferred item; copy the existing password to the new variable before planning. |
| `backend` | Replaces the generated backend. `type` is `s3` for AWS, `gcs` for GCP, `azurerm` for Azure, or `local` for any provider. |

Terraform command-line variables and variable files still override generated variable defaults. Check those inputs if the Terraform plan uses a different environment or region.

Prefer `databases` for database users and database names because it updates application connections together with the database. Review custom connection strings and services connected to several databases. AWS and Azure production applications can use a separate restricted application user; changing the administrator username preserves that restricted user.

## Supported resource attributes

| Resource type | Attributes |
| --- | --- |
| `aws_db_instance` | `identifier`, `username`, `db_name`, `storage_encrypted`, `kms_key_id`, `snapshot_identifier`, `deletion_protection`, `prevent_destroy` |
| `aws_docdb_cluster` | `cluster_identifier`, `master_username`, `storage_encrypted`, `kms_key_id`, `snapshot_identifier`, `deletion_protection`, `prevent_destroy` |
| `aws_docdb_cluster_instance` | `identifier`, `prevent_destroy` |
| `aws_elasticache_replication_group` | `replication_group_id`, `at_rest_encryption_enabled`, `kms_key_id`, `snapshot_name`, `prevent_destroy` |
| `aws_db_subnet_group`, `aws_elasticache_subnet_group`, `aws_docdb_subnet_group` | `name`, `name_prefix` |
| `aws_s3_bucket` | `bucket`, `prevent_destroy` |
| `google_sql_database_instance` | `name`, `encryption_key_name`, `deletion_protection`, `prevent_destroy` |
| `google_sql_database`, `google_sql_user`, `google_redis_instance`, `google_storage_bucket` | `name`, `prevent_destroy` |
| `azurerm_postgresql_flexible_server`, `azurerm_mysql_flexible_server` | `name`, `administrator_login`, `zone`, `prevent_destroy` |
| `azurerm_postgresql_flexible_server_database`, `azurerm_mysql_flexible_database`, `azurerm_redis_cache`, `azurerm_storage_account`, `azurerm_storage_container` | `name`, `prevent_destroy` |
| `azurerm_resource_group`, `azurerm_virtual_network`, `azurerm_subnet`, `azurerm_container_app_environment` | `name` |

`prevent_destroy` sets the resource's `lifecycle.prevent_destroy`. Setting an AWS subnet group's `name_prefix` removes its generated `name`.

If an existing RDS instance has no initial database, set `"db_name": null` for that `aws_db_instance`. For an encrypted snapshot restore, set the restored resource's identifier and, when creating it through Terraform, `snapshot_identifier` and `kms_key_id`. If you restored the database outside Terraform, import it and preserve its identifier and encryption settings.

## Supported backend settings

| Backend | `config` fields |
| --- | --- |
| `local` | `path` |
| `s3` | `bucket`, `key`, `region`, `encrypt`, `kms_key_id`, `dynamodb_table`, `use_lockfile`, `profile` |
| `gcs` | `bucket`, `prefix`, `kms_encryption_key` |
| `azurerm` | `resource_group_name`, `storage_account_name`, `container_name`, `key`, `subscription_id`, `tenant_id`, `use_azuread_auth` |

Keep backend credentials in the cloud provider's credential configuration. Unknown fields, unsupported attributes, and references to resources that are no longer generated stop generation without writing files. If you intentionally remove a datastore, remove or update its settings as well.

Put additional infrastructure in separate custom `.tf` or `.tf.json` files. For other edits to generated files, run `--preview` to review the difference between the destination and the new output. DoDeploy continues to refuse overwriting modified generated files unless `--force` is supplied.
