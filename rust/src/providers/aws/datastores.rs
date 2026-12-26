use super::*;

pub(super) fn datastore_network_section(ir: &ProjectIR) -> String {
    let mut groups = Vec::new();
    if ir.datastores.iter().any(|datastore| {
        matches!(
            datastore.engine,
            DatastoreEngine::Postgres | DatastoreEngine::Mysql
        )
    }) {
        groups.push(format!(
            "resource \"aws_db_subnet_group\" \"main\" {{\n  name = {}\n  subnet_ids = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n}}",
            scoped_name(ir, "db-subnets", 255)
        ));
    }
    if ir
        .datastores
        .iter()
        .any(|datastore| datastore.engine == DatastoreEngine::Redis)
    {
        groups.push(format!(
            "resource \"aws_elasticache_subnet_group\" \"main\" {{\n  name = {}\n  subnet_ids = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n}}",
            scoped_name(ir, "cache-subnets", 255)
        ));
    }
    if ir.datastores.iter().any(|datastore| {
        !matches!(
            datastore.engine,
            DatastoreEngine::Postgres | DatastoreEngine::Mysql | DatastoreEngine::Redis
        )
    }) {
        groups.push(format!(
            "resource \"aws_docdb_subnet_group\" \"main\" {{\n  name = {}\n  subnet_ids = [aws_subnet.private_a.id, aws_subnet.private_b.id]\n}}",
            scoped_name(ir, "docdb-subnets", 255)
        ));
    }
    groups.join("\n\n")
}

pub(super) fn datastore_block(ir: &ProjectIR, datastore: &Datastore) -> String {
    let block = match datastore.engine {
        DatastoreEngine::Postgres | DatastoreEngine::Mysql => rds_block(ir, datastore),
        DatastoreEngine::Redis => redis_block(ir, datastore),
        _ => docdb_block(ir, datastore),
    };
    let credentials = application_credentials_section(ir, datastore);
    if credentials.is_empty() {
        block
    } else {
        format!("{block}\n\n{credentials}")
    }
}

fn rds_block(ir: &ProjectIR, datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    let postgres = datastore.engine == DatastoreEngine::Postgres;
    let engine = if postgres { "postgres" } else { "mysql" };
    let version = resolve_database_version(ProviderId::Aws, datastore).version;
    let identity = database_identity(ir, datastore);
    let username = identity.username.unwrap_or_else(|| "dodeploy".to_string());
    let production = ir.meta.budget == Budget::Production;
    let backup_retention = if production { 30 } else { 7 };
    let identifier = scoped_name(ir, &label, 63);
    let final_snapshot = format!("\"{}-final\"", scoped_template(ir, &label, 63));
    let mut attrs = format!(
        "  identifier                 = {identifier}\n  engine                     = {}\n  engine_version             = {}\n  instance_class             = \"db.t3.micro\"\n  allocated_storage          = 20\n  username                   = {}\n",
        quote(engine),
        quote(&version),
        quote(&username)
    );
    if let Some(database) = identity.database {
        attrs.push_str(&format!(
            "  db_name                    = {}\n",
            quote(&database)
        ));
    }
    let password = admin_password_var(ir, datastore);
    attrs.push_str(&format!(
        "  password                   = var.{password}\n  storage_encrypted          = true\n  backup_retention_period    = {backup_retention}\n  deletion_protection        = {production}\n  multi_az                   = {production}\n  skip_final_snapshot        = false\n  final_snapshot_identifier  = {final_snapshot}\n  db_subnet_group_name       = aws_db_subnet_group.main.name\n  vpc_security_group_ids     = [aws_security_group.service_{label}.id]\n  publicly_accessible        = false"
    ));
    attrs.push_str(&protected_lifecycle(ir, datastore));
    format!("resource \"aws_db_instance\" \"{label}\" {{\n{attrs}\n}}")
}

fn protected_lifecycle(ir: &ProjectIR, datastore: &Datastore) -> String {
    let preconditions = credential_preconditions(ir, datastore);
    if ir.meta.budget != Budget::Production {
        return preconditions;
    }
    if preconditions.is_empty() {
        "\n\n  lifecycle {\n    prevent_destroy = true\n  }".to_string()
    } else {
        preconditions.replacen(
            "lifecycle {\n",
            "lifecycle {\n    prevent_destroy = true\n",
            1,
        )
    }
}

fn redis_block(ir: &ProjectIR, datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    let production = ir.meta.budget == Budget::Production;
    let clusters = if production { 2 } else { 1 };
    let retention = if production { 7 } else { 0 };
    let raw = scoped_template(ir, &label, 40);
    let password = admin_password_var(ir, datastore);
    let preconditions = protected_lifecycle(ir, datastore);
    format!(
        "resource \"aws_elasticache_replication_group\" \"{label}\" {{\n  replication_group_id       = {}\n  description                = \"Managed Redis cache for {raw}\"\n  engine                     = \"redis\"\n  node_type                  = \"cache.t3.micro\"\n  port                       = 6379\n  subnet_group_name          = aws_elasticache_subnet_group.main.name\n  security_group_ids         = [aws_security_group.service_{label}.id]\n  transit_encryption_enabled = true\n  at_rest_encryption_enabled = true\n  auth_token                 = var.{password}\n  automatic_failover_enabled = {production}\n  multi_az_enabled           = {production}\n  num_cache_clusters         = {clusters}\n  snapshot_retention_limit   = {retention}{preconditions}\n}}",
        scoped_name(ir, &label, 40)
    )
}

fn docdb_block(ir: &ProjectIR, datastore: &Datastore) -> String {
    let label = tf_name(&datastore.name);
    let production = ir.meta.budget == Budget::Production;
    let retention = if production { 30 } else { 7 };
    let password = admin_password_var(ir, datastore);
    let preconditions = protected_lifecycle(ir, datastore);
    let final_snapshot = scoped_template(ir, &label, 63);
    let mut out = format!(
        "resource \"aws_docdb_cluster\" \"{label}\" {{\n  cluster_identifier  = {}\n  engine              = \"docdb\"\n  master_username     = \"dodeploy\"\n  master_password     = var.{password}\n  storage_encrypted   = true\n  backup_retention_period = {retention}\n  deletion_protection = {production}\n  skip_final_snapshot = false\n  final_snapshot_identifier = \"{final_snapshot}-final\"\n  db_subnet_group_name = aws_docdb_subnet_group.main.name\n  vpc_security_group_ids = [aws_security_group.service_{label}.id]{preconditions}\n}}\n\nresource \"aws_docdb_cluster_instance\" \"{label}\" {{\n  cluster_identifier = aws_docdb_cluster.{label}.id\n  instance_class     = \"db.t3.medium\"\n}}",
        scoped_name(ir, &label, 63)
    );
    if production {
        out.push_str(&format!(
            "\n\nresource \"aws_docdb_cluster_instance\" \"{label}_replica\" {{\n  cluster_identifier = aws_docdb_cluster.{label}.id\n  instance_class     = \"db.t3.medium\"\n  availability_zone  = data.aws_availability_zones.available.names[1]\n}}"
        ));
    }
    out
}

pub(super) fn storage_block(storage: &StorageNode, ir: &ProjectIR) -> String {
    let label = tf_name(&storage.name);
    if storage.kind == StorageKind::SharedVolume || storage.kind == StorageKind::LocalVolume {
        return format!(
            "# TODO(dodeploy): volume {} deferred: IR lacks container mount paths. Define EFS mount targets, task volumes and container mountPoints manually before applying.",
            json_string(&storage.name)
        );
    }
    let base = scoped_template(ir, &label, 56);
    let random_label = format!("bucket_{label}");
    let bucket = format!("\"{base}-${{random_id.{random_label}.hex}}\"");
    format!(
        "resource \"random_id\" \"{random_label}\" {{\n  byte_length = 3\n}}\n\nresource \"aws_s3_bucket\" \"{label}\" {{\n  bucket = {bucket}\n  tags   = {{ Project = var.project_name }}\n}}\n\nresource \"aws_s3_bucket_public_access_block\" \"{label}\" {{\n  bucket = aws_s3_bucket.{label}.id\n\n  block_public_acls       = true\n  block_public_policy     = true\n  ignore_public_acls      = true\n  restrict_public_buckets = true\n}}"
    )
}
