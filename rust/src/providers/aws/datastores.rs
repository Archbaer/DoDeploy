use super::*;

pub(super) fn datastore_network_section(ir: &ProjectIR) -> String {
    let mut groups = Vec::new();
    if ir.datastores.iter().any(|datastore| {
        matches!(
            datastore.engine,
            DatastoreEngine::Postgres | DatastoreEngine::Mysql
        )
    }) {
        groups.push(
            r#"resource "aws_db_subnet_group" "main" {
  name_prefix = "dodeploy-"
  subnet_ids = [aws_subnet.private_a.id, aws_subnet.private_b.id]
}"#
            .to_string(),
        );
    }
    if ir
        .datastores
        .iter()
        .any(|datastore| datastore.engine == DatastoreEngine::Redis)
    {
        groups.push(format!(
            "resource \"aws_elasticache_subnet_group\" \"main\" {{\n  name = \"{}-cache\"\n  subnet_ids = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n}}",
            tf_name(&ir.meta.name)
        ));
    }
    if ir.datastores.iter().any(|datastore| {
        !matches!(
            datastore.engine,
            DatastoreEngine::Postgres | DatastoreEngine::Mysql | DatastoreEngine::Redis
        )
    }) {
        groups.push(
            r#"resource "aws_docdb_subnet_group" "main" {
  name_prefix = "dodeploy-"
  subnet_ids = [aws_subnet.private_a.id, aws_subnet.private_b.id]
}"#
            .to_string(),
        );
    }
    groups.join("\n\n")
}

pub(super) fn datastore_block(datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    if datastore.engine == DatastoreEngine::Postgres || datastore.engine == DatastoreEngine::Mysql {
        let engine = if datastore.engine == DatastoreEngine::Postgres {
            "postgres"
        } else {
            "mysql"
        };
        let version = resolve_database_version(ProviderId::Aws, datastore).version;
        return format!(
            "resource \"aws_db_instance\" \"{label}\" {{\n  identifier           = {}\n  engine               = {}\n  engine_version       = {}\n  instance_class       = \"db.t3.micro\"\n  allocated_storage    = 20\n  username             = \"dodeploy\"\n  password             = var.db_password\n  skip_final_snapshot  = true\n  db_subnet_group_name = aws_db_subnet_group.main.name\n  vpc_security_group_ids = [aws_security_group.service_{label}.id]\n  publicly_accessible = false\n}}",
            quote(&label),
            quote(engine),
            quote(&version)
        );
    }
    if datastore.engine == DatastoreEngine::Redis {
        return format!(
            "resource \"aws_elasticache_cluster\" \"{label}\" {{\n  cluster_id      = {}\n  engine          = \"redis\"\n  node_type       = \"cache.t3.micro\"\n  num_cache_nodes = 1\n  subnet_group_name = aws_elasticache_subnet_group.main.name\n  security_group_ids = [aws_security_group.service_{label}.id]\n}}",
            quote(&label)
        );
    }
    format!(
        "resource \"aws_docdb_cluster\" \"{label}\" {{\n  cluster_identifier  = {}\n  engine              = \"docdb\"\n  master_username     = \"dodeploy\"\n  master_password     = var.db_password\n  skip_final_snapshot = true\n  db_subnet_group_name = aws_docdb_subnet_group.main.name\n  vpc_security_group_ids = [aws_security_group.service_{label}.id]\n}}\n\nresource \"aws_docdb_cluster_instance\" \"{label}\" {{\n  cluster_identifier = aws_docdb_cluster.{label}.id\n  instance_class     = \"db.t3.medium\"\n}}",
        quote(&label)
    )
}

pub(super) fn storage_block(storage: &StorageNode, ir: &ProjectIR) -> String {
    let label = tf_name(&storage.name);
    if storage.kind == StorageKind::SharedVolume || storage.kind == StorageKind::LocalVolume {
        return format!(
            "# TODO(dodeploy): volume {} deferred: IR lacks container mount paths. Define EFS mount targets, task volumes and container mountPoints manually before applying.",
            json_string(&storage.name)
        );
    }
    format!(
        "resource \"aws_s3_bucket\" \"{label}\" {{\n  bucket = \"{}-{label}\"\n  tags   = {{ Project = var.project_name }}\n}}\n\nresource \"aws_s3_bucket_public_access_block\" \"{label}\" {{\n  bucket = aws_s3_bucket.{label}.id\n\n  block_public_acls       = true\n  block_public_policy     = true\n  ignore_public_acls      = true\n  restrict_public_buckets = true\n}}",
        tf_name(&ir.meta.name)
    )
}
