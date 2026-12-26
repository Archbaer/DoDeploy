use super::*;

pub(super) fn outputs_tf(ir: &ProjectIR) -> String {
    let mut lines = Vec::new();
    if !public_routes(ir).is_empty() {
        lines.push(
            r#"output "alb_dns_name" {
  value = aws_lb.main.dns_name
}"#
            .to_string(),
        );
    }
    if !ec2_unit_indices(ir).is_empty() {
        lines.push(
            r#"output "box_public_ip" {
  value = aws_instance.box.public_ip
}"#
            .to_string(),
        );
    }
    for &unit_idx in &apprunner_unit_indices(ir) {
        let label = tf_name(&ir.compute[unit_idx].name);
        lines.push(format!(
            "output \"apprunner_{label}_url\" {{\n  value = aws_apprunner_service.{label}.service_url\n}}"
        ));
    }
    for unit in &ir.compute {
        if needs_ecr(unit) {
            let label = tf_name(&unit.name);
            lines.push(format!(
                "output \"ecr_{label}_repository_url\" {{\n  value = aws_ecr_repository.{label}.repository_url\n}}"
            ));
        }
    }
    for datastore in &ir.datastores {
        let label = tf_name(&datastore.name);
        if uses_application_credentials(ir, datastore) {
            lines.push(format!(
                "output \"db_{label}_application_username\" {{\n  value = {}\n}}",
                quote(&application_username(ir, datastore))
            ));
            lines.push(format!(
                "output \"db_{label}_application_password\" {{\n  value     = {}\n  sensitive = true\n}}",
                application_password(datastore)
            ));
        }
        if datastore.engine == DatastoreEngine::Postgres
            || datastore.engine == DatastoreEngine::Mysql
        {
            lines.push(format!(
                "output \"db_{label}_address\" {{\n  value = aws_db_instance.{label}.address\n}}"
            ));
        } else if datastore.engine == DatastoreEngine::Redis {
            lines.push(format!(
                "output \"cache_{label}_address\" {{\n  value = aws_elasticache_replication_group.{label}.primary_endpoint_address\n}}"
            ));
        } else {
            lines.push(format!(
                "output \"db_{label}_endpoint\" {{\n  value = aws_docdb_cluster.{label}.endpoint\n}}"
            ));
        }
    }
    for storage in &ir.storage {
        if storage.kind == StorageKind::StaticAssets || storage.kind == StorageKind::Uploads {
            let label = tf_name(&storage.name);
            lines.push(format!(
                "output \"bucket_{label}\" {{\n  value = aws_s3_bucket.{label}.bucket\n}}"
            ));
        }
    }
    format!("{HEADER}{}", lines.join("\n\n"))
}
