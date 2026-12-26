use super::*;

pub(super) const LEGACY_ENVIRONMENT_VAR: &str = "azure_legacy_container_apps";

pub(super) fn reserved_variables(ir: &ProjectIR) -> IndexSet<String> {
    let mut reserved = IndexSet::new();
    reserved.insert(LEGACY_ENVIRONMENT_VAR.to_string());
    reserved.insert(crate::providers::connection_options::CA_VARIABLE.to_string());
    for d in connections::relational_datastores(ir) {
        reserved.insert(connections::admin_password_var(ir, d));
        if connections::restricted_database_users(ir) {
            reserved.insert(connections::app_password_var(d));
        }
    }
    reserved
}

fn password_variable(name: &str, description: &str, validate: bool) -> String {
    let validation = if validate {
        let v = format!("var.{name}");
        format!(
            r#"
  validation {{
    condition = try(
      length({v}) >= 8 && length({v}) <= 128 &&
      (
        (can(regex("[a-z]", {v})) ? 1 : 0) +
        (can(regex("[A-Z]", {v})) ? 1 : 0) +
        (can(regex("[0-9]", {v})) ? 1 : 0) +
        (can(regex("[^A-Za-z0-9_]", {v})) ? 1 : 0)
      ) >= 3,
      false
    )
    error_message = "{name} must be 8-128 characters and contain at least three of: lowercase letters, uppercase letters, digits, and special characters."
  }}
"#
        )
    } else {
        String::new()
    };
    format!(
        "variable \"{name}\" {{\n  type        = string\n  sensitive   = true\n  description = {}\n{validation}}}\n\n",
        quote(description)
    )
}

pub(super) fn database_variables(ir: &ProjectIR) -> String {
    let databases = connections::relational_datastores(ir);
    let mut out = password_variable(
        "db_password",
        "Administrator password for managed databases — set via TF_VAR_db_password or a secrets backend",
        !databases.is_empty(),
    );
    for d in &databases {
        let admin = connections::admin_password_var(ir, d);
        if admin != "db_password" {
            out.push_str(&password_variable(
                &admin,
                &format!(
                    "Administrator password for database {} — set via TF_VAR_{admin}",
                    d.name
                ),
                true,
            ));
        }
        if connections::restricted_database_users(ir) {
            let app = connections::app_password_var(d);
            out.push_str(&password_variable(
                &app,
                &format!(
                    "Restricted application user password for database {} — set via TF_VAR_{app}",
                    d.name
                ),
                true,
            ));
        }
    }
    out.push_str(
        r#"variable "azure_legacy_container_apps" {
  type        = bool
  default     = false
  nullable    = false
  description = "Preserve an existing Consumption-only Container Apps environment and its undelegated subnet"
}

"#,
    );
    out
}

pub(super) fn credential_checks(ir: &ProjectIR) -> String {
    let mut names = Vec::new();
    for d in connections::relational_datastores(ir) {
        names.push(connections::admin_password_var(ir, d));
        if connections::restricted_database_users(ir) {
            names.push(connections::app_password_var(d));
        }
    }
    if names.len() < 2 {
        return String::new();
    }
    let list = names
        .iter()
        .map(|name| format!("var.{name}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"resource "terraform_data" "database_password_separation" {{
  lifecycle {{
    precondition {{
      condition     = nonsensitive(length(distinct([{list}])) == {})
      error_message = "Each Azure database administrator and application user must have a distinct password."
    }}
  }}
}}"#,
        names.len()
    )
}

pub(super) fn redis_enabled(ir: &ProjectIR) -> bool {
    ir.meta.budget == Budget::Production
        && ir
            .datastores
            .iter()
            .any(|d| d.engine == DatastoreEngine::Redis)
}

pub(super) fn redis_network() -> String {
    r#"resource "azurerm_subnet" "private_endpoints" {
  name                              = "${local.name_prefix}-private-endpoints"
  resource_group_name               = azurerm_resource_group.main.name
  virtual_network_name              = azurerm_virtual_network.main.name
  address_prefixes                  = [cidrsubnet(var.vpc_cidr, 8, 4)]
  private_endpoint_network_policies = "Disabled"
}

resource "azurerm_private_dns_zone" "redis" {
  name                = "privatelink.redis.cache.windows.net"
  resource_group_name = azurerm_resource_group.main.name
}

resource "azurerm_private_dns_zone_virtual_network_link" "redis" {
  name                  = "${local.name_prefix}-redis-dns"
  resource_group_name   = azurerm_resource_group.main.name
  private_dns_zone_name = azurerm_private_dns_zone.redis.name
  virtual_network_id    = azurerm_virtual_network.main.id
}"#
    .to_string()
}

pub(super) fn redis_private_endpoint(label: &str) -> String {
    let cloud_label = bounded_cloud_name(label, CLOUD_LABEL_MAX);
    format!(
        r#"resource "azurerm_private_endpoint" "{label}-redis" {{
  name                = "${{local.name_prefix}}-{cloud_label}-redis-pe"
  location            = azurerm_resource_group.main.location
  resource_group_name = azurerm_resource_group.main.name
  subnet_id           = azurerm_subnet.private_endpoints.id

  private_service_connection {{
    name                           = "{cloud_label}-redis"
    private_connection_resource_id = azurerm_redis_cache.{label}.id
    subresource_names              = ["redisCache"]
    is_manual_connection           = false
  }}

  private_dns_zone_group {{
    name                 = "redis"
    private_dns_zone_ids = [azurerm_private_dns_zone.redis.id]
  }}

  depends_on = [azurerm_private_dns_zone_virtual_network_link.redis]
}}"#
    )
}
