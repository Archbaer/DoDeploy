use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

pub const MANIFEST: &str = ".dodeploy-manifest.json";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<crate::ir::ProviderId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    budget: Option<crate::ir::Budget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generator_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password_variables: Option<crate::credentials::PasswordMappings>,
}

impl Manifest {
    fn new(files: BTreeMap<String, String>, metadata: DeploymentMetadata) -> Self {
        Self {
            schema_version: 1,
            files,
            provider: metadata.provider,
            budget: metadata.budget,
            region: metadata.region,
            generator_version: metadata.generator_version,
            password_variables: metadata.password_variables,
        }
    }

    fn metadata(&self) -> DeploymentMetadata {
        DeploymentMetadata {
            provider: self.provider,
            budget: self.budget,
            region: self.region.clone(),
            generator_version: self.generator_version.clone(),
            password_variables: self.password_variables.clone(),
        }
    }
}

/// Optional metadata keeps manifests written by earlier releases readable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DeploymentMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::ir::ProviderId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<crate::ir::Budget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_variables: Option<crate::credentials::PasswordMappings>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PreviousDeployment {
    pub exists: bool,
    pub metadata: DeploymentMetadata,
    pub files: IndexMap<String, String>,
    pub providers: BTreeSet<String>,
}

#[derive(Debug)]
struct Existing {
    content: Vec<u8>,
    permissions: fs::Permissions,
}

#[derive(Debug)]
struct Change {
    name: String,
    before: Option<Existing>,
    after: Option<Vec<u8>>,
}

pub fn write_tf_fileset(
    dir: &str,
    files: &IndexMap<String, String>,
) -> Result<Vec<String>, String> {
    write_tf_fileset_with_force(dir, files, false)
}

/// Write a generated fileset, preserving files that DoDeploy does not own.
/// `force` permits replacing or deleting conflicting regular files.
pub fn write_tf_fileset_with_force(
    dir: &str,
    files: &IndexMap<String, String>,
    force: bool,
) -> Result<Vec<String>, String> {
    write_internal(dir, files, force, None)
}

pub(crate) fn write_deployment(
    dir: &str,
    files: &IndexMap<String, String>,
    force: bool,
    context: &WriteContext<'_>,
) -> Result<Vec<String>, String> {
    write_internal(dir, files, force, Some(context))
}

fn write_internal(
    dir: &str,
    files: &IndexMap<String, String>,
    force: bool,
    context: Option<&WriteContext<'_>>,
) -> Result<Vec<String>, String> {
    let mut names = BTreeSet::new();
    for name in files.keys() {
        validate_name(name)?;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(format!("duplicate generated filename: {name}"));
        }
    }

    let path = if dir.is_empty() {
        Path::new(".")
    } else {
        Path::new(dir)
    };
    let mut created = Vec::new();
    let mut ancestor = path;
    while !ancestor.as_os_str().is_empty() {
        match fs::symlink_metadata(ancestor) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                created.push(ancestor.to_path_buf());
            }
            _ => break,
        }
        match ancestor.parent() {
            Some(parent) => ancestor = parent,
            None => break,
        }
    }

    let result = (|| {
        fs::create_dir_all(path)
            .map_err(|error| format!("cannot create output directory: {error}"))?;
        let _lock = lock_directory(path)?;
        let changes = plan_with_context(path, files, force, context)?;
        commit(path, &changes, None)?;
        Ok(files.keys().cloned().collect())
    })();
    if result.is_err() {
        for directory in created {
            let _ = fs::remove_dir(directory);
        }
    }
    result
}

fn lock_directory(dir: &Path) -> Result<Option<fs::File>, String> {
    #[cfg(unix)]
    {
        let file = fs::File::open(dir)
            .map_err(|error| format!("cannot open output directory: {error}"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(fs::TryLockError::WouldBlock) => {
                Err("another generation is writing to this output directory".to_string())
            }
            Err(fs::TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => {
                Ok(None)
            }
            Err(fs::TryLockError::Error(error)) => {
                Err(format!("cannot lock output directory: {error}"))
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(None)
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    let valid = name.len() > 3
        && name.ends_with(".tf")
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | ':') || ch.is_control());
    if valid {
        Ok(())
    } else {
        Err(format!(
            "unsafe Terraform filename {name:?}; expected a plain .tf filename"
        ))
    }
}

fn read_existing(dir: &Path, name: &str) -> Result<Option<Existing>, String> {
    let path = dir.join(name);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect {name}: {error}")),
    };
    if !metadata.file_type().is_file() {
        return Err(format!(
            "refusing to change {name}: expected a regular file; symbolic links and directories are preserved"
        ));
    }
    let content = fs::read(&path).map_err(|error| format!("cannot read {name}: {error}"))?;
    Ok(Some(Existing {
        content,
        permissions: metadata.permissions(),
    }))
}

fn parse_manifest(manifest_file: Option<&Existing>) -> Result<Option<Manifest>, String> {
    match manifest_file {
        Some(existing) => {
            let parsed: Manifest = serde_json::from_slice(&existing.content).map_err(|error| {
                format!(
                    "cannot read {MANIFEST}: {error}; restore the manifest or generate into a new directory"
                )
            })?;
            if parsed.schema_version != 1 {
                return Err(format!(
                    "unsupported {MANIFEST} schema version {}",
                    parsed.schema_version
                ));
            }
            let mut seen = BTreeSet::new();
            for name in parsed.files.keys() {
                validate_name(name)?;
                if !seen.insert(name.to_ascii_lowercase()) {
                    return Err(format!("duplicate filename in {MANIFEST}: {name}"));
                }
            }
            if let Some(mappings) = &parsed.password_variables {
                crate::credentials::validate(mappings)?;
            }
            Ok(Some(parsed))
        }
        None => Ok(None),
    }
}

pub(crate) fn output_path(dir: &str) -> &Path {
    if dir.is_empty() {
        Path::new(".")
    } else {
        Path::new(dir)
    }
}

/// Read only the Terraform files owned by DoDeploy, without creating anything.
pub(crate) fn previous_deployment(dir: &str) -> Result<PreviousDeployment, String> {
    previous_at(output_path(dir))
}

fn previous_at(path: &Path) -> Result<PreviousDeployment, String> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(format!("output path {} is not a directory", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(PreviousDeployment::default());
        }
        Err(error) => return Err(format!("cannot inspect output directory: {error}")),
    }
    let manifest_file = read_existing(path, MANIFEST)?;
    let manifest = parse_manifest(manifest_file.as_ref())?;
    let mut previous = PreviousDeployment::default();
    let mut names = Vec::new();
    if let Some(manifest) = &manifest {
        previous.exists = true;
        previous.metadata = manifest.metadata();
        names.extend(manifest.files.keys().cloned());
    } else {
        let entries =
            fs::read_dir(path).map_err(|error| format!("cannot read output directory: {error}"))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("cannot read output directory: {error}"))?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if validate_name(&name).is_err() {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(|error| format!("cannot inspect {name}: {error}"))?;
            if kind.is_file() {
                let content = fs::read(entry.path())
                    .map_err(|error| format!("cannot read {name}: {error}"))?;
                if content.starts_with(b"# Generated by DoDeploy") {
                    names.push(name);
                }
            }
        }
        names.sort();
        previous.exists = !names.is_empty();
    }
    for name in names {
        if let Some(existing) = read_existing(path, &name)? {
            // Invalid UTF-8 remains subject to the writer's conflict checks.
            if let Ok(content) = String::from_utf8(existing.content) {
                previous.files.insert(name, content);
            }
        }
    }
    if let Some(provider) = previous.metadata.provider {
        previous.providers.insert(provider.as_str().to_string());
    } else {
        previous.providers.extend(
            crate::terraform::providers(&previous.files)
                .into_iter()
                .map(str::to_string),
        );
    }
    Ok(previous)
}

pub(crate) fn provider_conflict(
    previous: &PreviousDeployment,
    provider: crate::ir::ProviderId,
) -> Option<String> {
    if previous
        .providers
        .iter()
        .any(|existing| existing != provider.as_str())
    {
        let existing = previous
            .providers
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "output directory contains a deployment for {existing}; refusing to switch it to {}. Generate into a new output directory and use separate Terraform state, or pass --allow-provider-change (MCP: allowProviderChange) to approve replacing this configuration",
            provider.as_str()
        ))
    } else {
        None
    }
}

pub(crate) fn read_regular(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    if !metadata.file_type().is_file() {
        return Err(format!(
            "cannot read {}: expected a regular file; symbolic links and directories are preserved",
            path.display()
        ));
    }
    fs::read(path)
        .map(Some)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// Read unmanaged Terraform files that remain in the destination.
pub(crate) fn custom_terraform(
    dir: &str,
    generated: &IndexMap<String, String>,
    warnings: &mut Vec<crate::ir::Diagnostic>,
) -> Result<IndexMap<String, String>, String> {
    let path = output_path(dir);
    if !path.exists() {
        return Ok(IndexMap::new());
    }
    let manifest_file = read_existing(path, MANIFEST)?;
    let manifest = parse_manifest(manifest_file.as_ref())?;
    let mut result = BTreeMap::new();
    for entry in
        fs::read_dir(path).map_err(|error| format!("cannot read output directory: {error}"))?
    {
        let entry = entry.map_err(|error| format!("cannot read output directory: {error}"))?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !(name.ends_with(".tf") || name.ends_with(".tf.json")) {
            continue;
        }
        if generated.contains_key(&name)
            || manifest
                .as_ref()
                .is_some_and(|manifest| manifest.files.contains_key(&name))
        {
            continue;
        }
        let content = read_regular(&entry.path()).and_then(|content| {
            content
                .map(String::from_utf8)
                .transpose()
                .map_err(|_| format!("cannot inspect custom Terraform file {name}: invalid UTF-8"))
        });
        match content {
            Ok(Some(content)) => {
                result.insert(name, content);
            }
            Ok(None) => {}
            Err(message) => warnings.push(crate::ir::Diagnostic::manual_requirement(
                crate::ir::DiagnosticStage::Write,
                format!("{message}; check this custom file for references to removed resources"),
            )),
        }
    }
    Ok(result.into_iter().collect())
}

pub(crate) struct WriteContext<'a> {
    pub metadata: DeploymentMetadata,
    pub previous: &'a PreviousDeployment,
    pub allow_provider_change: bool,
    pub settings_copy: Option<Vec<u8>>,
}

#[cfg(test)]
fn plan(dir: &Path, files: &IndexMap<String, String>, force: bool) -> Result<Vec<Change>, String> {
    plan_with_context(dir, files, force, None)
}

fn normalize_lf(content: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(content.len());
    let mut i = 0;
    while i < content.len() {
        if content[i] == b'\r' && content.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        result.push(content[i]);
        i += 1;
    }
    result
}

fn matches_checksum(content: &[u8], hash: &str) -> bool {
    if hash == sha256(content) {
        return true;
    }
    let normalized = normalize_lf(content);
    normalized != content && hash == sha256(&normalized)
}

fn equivalent(a: &[u8], b: &[u8]) -> bool {
    a == b || normalize_lf(a) == normalize_lf(b)
}

/// Inspect the destination without creating or locking it.
pub(crate) fn preview_destination(
    dir: &str,
    files: &IndexMap<String, String>,
    context: &WriteContext<'_>,
) -> Result<(), String> {
    let path = output_path(dir);
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot inspect output directory: {error}")),
        Ok(_) => plan_with_context(path, files, false, Some(context)).map(|_| ()),
    }
}

fn plan_with_context(
    dir: &Path,
    files: &IndexMap<String, String>,
    force: bool,
    context: Option<&WriteContext<'_>>,
) -> Result<Vec<Change>, String> {
    let manifest_file = read_existing(dir, MANIFEST)?;
    let manifest = parse_manifest(manifest_file.as_ref())?;

    if let Some(context) = context {
        let current = previous_at(dir)?;
        if current.exists != context.previous.exists
            || current.metadata != context.previous.metadata
            || current.files != context.previous.files
            || current.providers != context.previous.providers
        {
            return Err(
                "output directory changed during generation; retry after reviewing it".to_string(),
            );
        }
        if let Some(provider) = context.metadata.provider
            && !context.allow_provider_change
            && let Some(message) = provider_conflict(&current, provider)
        {
            return Err(message);
        }
    }

    let mut conflicts = Vec::new();
    let mut legacy = Vec::new();
    let mut changes = Vec::new();

    for (name, content) in files {
        let existing = read_existing(dir, name)?;
        if let Some(current) = &existing {
            if current.content == content.as_bytes() {
                continue;
            }
            let same = equivalent(&current.content, content.as_bytes());
            // Preserve an equivalent read-only file; its normalized checksum
            // remains valid for later regeneration.
            if same && current.permissions.readonly() {
                continue;
            }
            let owned = manifest
                .as_ref()
                .and_then(|manifest| manifest.files.get(name));
            let unchanged =
                owned.is_some_and(|hash| matches_checksum(&current.content, hash)) || same;
            if !force && (!unchanged || current.permissions.readonly()) {
                let reason = match owned {
                    Some(_) if unchanged => "read-only",
                    Some(_) => "modified since last generation",
                    None => "existing file without a DoDeploy manifest entry",
                };
                conflicts.push(format!("{name} ({reason})"));
            }
        }
        changes.push(Change {
            name: name.clone(),
            before: existing,
            after: Some(content.as_bytes().to_vec()),
        });
    }

    if let Some(manifest) = &manifest {
        for (name, hash) in &manifest.files {
            if files.contains_key(name) {
                continue;
            }
            if let Some(current) = read_existing(dir, name)? {
                if !force
                    && (!matches_checksum(&current.content, hash) || current.permissions.readonly())
                {
                    conflicts.push(format!(
                        "{name} (obsolete file was modified or is read-only)"
                    ));
                }
                changes.push(Change {
                    name: name.clone(),
                    before: Some(current),
                    after: None,
                });
            }
        }
    } else {
        // Older releases did not record ownership. Never delete their files
        // automatically, but stop before leaving obsolete Terraform behind.
        let entries =
            fs::read_dir(dir).map_err(|error| format!("cannot read output directory: {error}"))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("cannot read output directory: {error}"))?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !name.ends_with(".tf") || files.contains_key(&name) {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(|error| format!("cannot inspect {name}: {error}"))?;
            if kind.is_file() {
                let content = fs::read(entry.path())
                    .map_err(|error| format!("cannot read {name}: {error}"))?;
                if content.starts_with("# Generated by DoDeploy".as_bytes()) {
                    legacy.push(name);
                }
            }
        }
    }

    legacy.sort();
    let mut errors = Vec::new();
    if !conflicts.is_empty() {
        errors.push(format!(
            "refusing to overwrite or remove protected files: {}; preview the new output, or rerun with --force to discard these changes",
            conflicts.join(", ")
        ));
    }
    if !legacy.is_empty() {
        errors.push(format!(
            "obsolete Terraform files from an earlier DoDeploy version have no manifest: {}; review and move these files out of the output directory, or generate into a new directory",
            legacy.join(", ")
        ));
    }
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }

    let metadata = match context {
        Some(context) => context.metadata.clone(),
        None => manifest
            .as_ref()
            .map(Manifest::metadata)
            .unwrap_or_default(),
    };
    let next = Manifest::new(
        files
            .iter()
            .map(|(name, content)| (name.clone(), sha256(content.as_bytes())))
            .collect(),
        metadata,
    );
    let mut manifest_content = serde_json::to_vec_pretty(&next)
        .map_err(|error| format!("cannot serialize {MANIFEST}: {error}"))?;
    manifest_content.push(b'\n');
    if manifest_file
        .as_ref()
        .is_none_or(|existing| !equivalent(&existing.content, &manifest_content))
    {
        if let Some(existing) = &manifest_file
            && existing.permissions.readonly()
            && !force
        {
            return Err(format!(
                "refusing to overwrite read-only {MANIFEST}; rerun with --force to replace it"
            ));
        }
        changes.push(Change {
            name: MANIFEST.to_string(),
            before: manifest_file,
            after: Some(manifest_content),
        });
    }
    if let Some(content) = context.and_then(|context| context.settings_copy.as_ref()) {
        let name = crate::settings::SETTINGS;
        if read_existing(dir, name)?.is_some() {
            return Err(format!(
                "{name} changed during generation; retry after reviewing it"
            ));
        }
        changes.push(Change {
            name: name.to_string(),
            before: None,
            after: Some(content.clone()),
        });
    }
    Ok(changes)
}

fn same_content(dir: &Path, name: &str, expected: Option<&[u8]>) -> Result<bool, String> {
    let current = read_existing(dir, name)?;
    Ok(current.as_ref().map(|file| file.content.as_slice()) == expected)
}

fn stage_file(
    path: &Path,
    content: &[u8],
    permissions: Option<&fs::Permissions>,
) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(content)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions.clone())?;
    }
    file.sync_all()
}

fn commit(dir: &Path, changes: &[Change], fail_after: Option<usize>) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    let staging = tempfile::Builder::new()
        .prefix(".dodeploy-staging-")
        .tempdir_in(dir)
        .map_err(|error| format!("cannot stage output files: {error}"))?;
    let staged = |index: usize| -> PathBuf { staging.path().join(format!("new-{index}")) };
    let backup = |index: usize| -> PathBuf { staging.path().join(format!("old-{index}")) };

    for (index, change) in changes.iter().enumerate() {
        let result = (|| {
            if let Some(after) = &change.after {
                stage_file(
                    &staged(index),
                    after,
                    change.before.as_ref().map(|before| &before.permissions),
                )?;
            }
            if let Some(before) = &change.before {
                stage_file(&backup(index), &before.content, Some(&before.permissions))?;
            }
            Ok::<(), io::Error>(())
        })();
        result.map_err(|error| format!("failed to stage {}: {error}", change.name))?;
    }

    let mut applied = 0;
    let mut failure = None;
    for (index, change) in changes.iter().enumerate() {
        let result = (|| {
            if fail_after == Some(index) {
                return Err("injected write failure".to_string());
            }
            if !same_content(
                dir,
                &change.name,
                change.before.as_ref().map(|file| file.content.as_slice()),
            )? {
                return Err(format!(
                    "{} changed during generation; retry after reviewing it",
                    change.name
                ));
            }
            let target = dir.join(&change.name);
            if change.after.is_some() {
                fs::rename(staged(index), &target)
            } else {
                fs::remove_file(&target)
            }
            .map_err(|error| format!("failed to write {}: {error}", change.name))
        })();
        match result {
            Ok(()) => applied += 1,
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }

    if let Some(error) = failure {
        let mut rollback_errors = Vec::new();
        for index in (0..applied).rev() {
            let change = &changes[index];
            let target = dir.join(&change.name);
            let restored = if change.before.is_some() {
                fs::rename(backup(index), &target)
            } else {
                fs::remove_file(&target)
            };
            if let Err(error) = restored {
                rollback_errors.push(format!("{}: {error}", change.name));
            }
        }
        if !rollback_errors.is_empty() {
            let saved = staging.keep();
            return Err(format!(
                "{error}; rollback failed for {}; recovery files are in {}",
                rollback_errors.join(", "),
                saved.display()
            ));
        }
        return Err(format!("{error}; previous output restored"));
    }
    Ok(())
}

/// Stable SHA-256 checksums for detecting edits to generated files.
fn sha256(content: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut data = content.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&((content.len() as u64) * 8).to_be_bytes());

    for chunk in data.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (value, added) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *value = value.wrapping_add(added);
        }
    }
    let mut out = String::with_capacity(64);
    for value in state {
        let _ = write!(out, "{value:08x}");
    }
    out
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;
