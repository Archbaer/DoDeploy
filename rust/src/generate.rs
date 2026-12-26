use std::fs;

use std::io::Read;

use indexmap::IndexMap;

use crate::interview::{InterviewDriver, InterviewError, InterviewResult, run_interview};
use crate::ir::{
    Budget, Diagnostic, DiagnosticSeverity, DiagnosticStage, Meta, NetworkIR, ProjectIR,
    ProviderId, Recommendation, Source,
};
use crate::providers;
use crate::write::{DeploymentMetadata, WriteContext, write_deployment};

pub struct GenerateOptions<'a> {
    pub compose_path: Option<&'a str>,
    pub spec_path: Option<&'a str>,
    pub provider: Option<ProviderId>,
    pub budget: Option<Budget>,
    pub project_name: Option<&'a str>,
    pub out_dir: &'a str,
    pub interview: bool,
    pub preview: bool,
}

/// Additional controls for protecting output and checking deployment readiness.
#[derive(Debug, Clone, Default)]
pub struct GenerationControls {
    pub force: bool,
    pub strict_production: bool,
    pub allow_provider_change: bool,
    pub region: Option<String>,
    /// Existing deployment from which to preserve settings when writing elsewhere.
    pub previous_out: Option<String>,
    pub settings: Option<String>,
}

pub enum GenerateOutcome {
    Success {
        provider: ProviderId,
        files_written: Vec<String>,
        preview: Option<IndexMap<String, String>>,
        diagnostics: Vec<Diagnostic>,
        recommendations: Vec<Recommendation>,
        deferred: Vec<String>,
    },
    Error {
        provider: Option<ProviderId>,
        diagnostics: Vec<Diagnostic>,
    },
}

/// Outcome of a generation that may have been cancelled by an interactive driver.
pub enum GenerateDriverOutcome {
    Outcome(GenerateOutcome),
    Cancelled(String),
}

fn error_outcome(provider: Option<ProviderId>, diagnostics: Vec<Diagnostic>) -> GenerateOutcome {
    GenerateOutcome::Error {
        provider,
        diagnostics,
    }
}

fn fail(provider: Option<ProviderId>, message: impl Into<String>) -> GenerateOutcome {
    error_outcome(
        provider,
        vec![Diagnostic::error(DiagnosticStage::Compose, message)],
    )
}

fn default_region(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Aws => "us-east-1",
        ProviderId::Gcp => "us-central1",
        ProviderId::Azure => "eastus",
    }
}

fn read_spec(spec_path: &str) -> Result<String, Diagnostic> {
    if spec_path == "-" {
        let mut content = String::new();
        std::io::stdin()
            .read_to_string(&mut content)
            .map_err(|error| {
                Diagnostic::error(
                    DiagnosticStage::Spec,
                    format!("cannot read spec from stdin: {error}"),
                )
            })?;
        return Ok(content);
    }
    fs::read_to_string(spec_path).map_err(|_| {
        Diagnostic::error(
            DiagnosticStage::Spec,
            format!("cannot read spec file: {spec_path}"),
        )
    })
}

fn parse_spec(content: &str) -> Result<ProjectIR, Diagnostic> {
    let error = |message: String| Diagnostic::error(DiagnosticStage::Spec, message);
    let value: serde_json::Value =
        serde_json::from_str(content).map_err(|e| error(format!("invalid spec JSON: {e}")))?;
    let unknown = crate::spec::unknown_fields(&value);
    if !unknown.is_empty() {
        return Err(error(format!("invalid spec JSON: {}", unknown.join("; "))));
    }
    serde_json::from_str(content).map_err(|e| {
        // Serde includes unexpected scalar values in some errors. Keep the
        // location and error category without echoing potentially secret input.
        let message = e.to_string();
        let safe = if message.starts_with("unknown variant")
            || message.starts_with("invalid type")
            || message.starts_with("invalid value")
        {
            let category = message
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ");
            format!(
                "{category} at line {} column {}; value omitted",
                e.line(),
                e.column()
            )
        } else {
            message
        };
        error(format!("invalid spec JSON: {safe}"))
    })
}

pub fn generate_project(options: &GenerateOptions<'_>) -> GenerateOutcome {
    match generate_project_with_driver(options, None) {
        GenerateDriverOutcome::Outcome(outcome) => outcome,
        GenerateDriverOutcome::Cancelled(message) => error_outcome(
            options.provider,
            vec![Diagnostic::error(DiagnosticStage::Interview, message)],
        ),
    }
}

pub fn generate_project_with_driver(
    options: &GenerateOptions<'_>,
    driver: Option<&mut dyn InterviewDriver>,
) -> GenerateDriverOutcome {
    generate_project_with_controls(options, driver, GenerationControls::default())
}

pub fn generate_project_with_controls(
    options: &GenerateOptions<'_>,
    driver: Option<&mut dyn InterviewDriver>,
    controls: GenerationControls,
) -> GenerateDriverOutcome {
    match generate_project_inner(options, driver, controls) {
        Ok(outcome) => GenerateDriverOutcome::Outcome(outcome),
        Err(InterviewError::Cancelled(message)) => GenerateDriverOutcome::Cancelled(message),
        Err(InterviewError::Failed(message)) => GenerateDriverOutcome::Outcome(error_outcome(
            options.provider,
            vec![Diagnostic::error(DiagnosticStage::Interview, message)],
        )),
    }
}

fn generate_project_inner(
    options: &GenerateOptions<'_>,
    driver: Option<&mut dyn InterviewDriver>,
    controls: GenerationControls,
) -> Result<GenerateOutcome, InterviewError> {
    let mut diagnostics = Vec::new();
    let from_spec = options.spec_path.is_some();
    let interview = options.interview && !from_spec;
    let mut ir = match options.spec_path {
        Some(spec_path) => {
            let content = match read_spec(spec_path) {
                Ok(content) => content,
                Err(diagnostic) => {
                    return Ok(error_outcome(options.provider, vec![diagnostic]));
                }
            };
            match parse_spec(&content) {
                Ok(ir) => ir,
                Err(diagnostic) => {
                    return Ok(error_outcome(options.provider, vec![diagnostic]));
                }
            }
        }
        None => match options.compose_path {
            Some(path) => {
                let content = match fs::read_to_string(path) {
                    Ok(content) => content,
                    Err(_) => {
                        return Ok(fail(
                            options.provider,
                            format!("cannot read compose file: {path}"),
                        ));
                    }
                };
                match crate::compose::normalize_source_at(std::path::Path::new(path), &content) {
                    Ok(normalized) => {
                        diagnostics.extend(normalized.diagnostics);
                        normalized.ir
                    }
                    Err(errors) => {
                        if let Some(first) = errors
                            .iter()
                            .find(|diagnostic| diagnostic.stage == DiagnosticStage::Parse)
                        {
                            return Ok(fail(
                                options.provider,
                                format!("invalid compose file: {}", first.message),
                            ));
                        }
                        return Ok(error_outcome(options.provider, errors));
                    }
                }
            }
            None => {
                if !interview {
                    return Ok(fail(
                        options.provider,
                        "no compose file given — drop --no-interview to answer a few questions instead",
                    ));
                }
                let project_name = options.project_name.unwrap_or("app");
                if project_name.trim().is_empty() {
                    return Ok(fail(
                        options.provider,
                        "project name must not be empty — pass --name <name>",
                    ));
                }
                ProjectIR {
                    meta: Meta::new(project_name, Source::Interview),
                    compute: Vec::new(),
                    datastores: Vec::new(),
                    storage: Vec::new(),
                    network: NetworkIR::default(),
                    datastore_contracts: Vec::new(),
                    external_services: Vec::new(),
                }
            }
        },
    };

    let original_provider = ir.meta.provider;
    if let Some(provider) = options.provider {
        ir.meta.provider = provider;
    } else if !interview && !from_spec {
        return Ok(fail(
            None,
            "provider required in non-interactive mode: pass --provider aws|gcp|azure",
        ));
    }

    if let Some(budget) = options.budget {
        ir.meta.budget = budget;
    }

    if let Some(region) = &controls.region {
        if region.trim().is_empty() {
            return Ok(error_outcome(
                Some(ir.meta.provider),
                vec![Diagnostic::error(
                    DiagnosticStage::Spec,
                    "region must not be empty",
                )],
            ));
        }
        ir.meta.region = region.trim().to_string();
    } else if from_spec && original_provider != ir.meta.provider {
        let previous_region = ir.meta.region.clone();
        let region = default_region(ir.meta.provider);
        ir.meta.region = region.to_string();
        diagnostics.push(Diagnostic::warning(
            DiagnosticStage::Spec,
            format!(
                "provider changed from {} to {}; the spec region {:?} was replaced by the destination default {:?}; pass --region (MCP: region) to choose another region",
                original_provider.as_str(),
                ir.meta.provider.as_str(),
                previous_region,
                region
            ),
        ));
    } else if !interview && ir.meta.region == "us-east-1" && ir.meta.provider != ProviderId::Aws {
        ir.meta.region = default_region(ir.meta.provider).to_string();
    }

    if from_spec {
        let issues = crate::ir::validate_ir(&ir);
        if !issues.is_empty() {
            let diagnostics = issues
                .into_iter()
                .map(|issue| Diagnostic::error(DiagnosticStage::Spec, issue))
                .collect();
            return Ok(error_outcome(Some(ir.meta.provider), diagnostics));
        }
    }

    if interview {
        let Some(driver) = driver else {
            return Ok(fail(
                options.provider,
                "interview requested but no interview driver is available",
            ));
        };
        match run_interview(&ir, driver, options.provider, options.budget)? {
            InterviewResult::Ok {
                value,
                diagnostics: interview_diagnostics,
            } => {
                ir = value;
                diagnostics.extend(interview_diagnostics);
            }
            InterviewResult::Failed {
                diagnostics: interview_diagnostics,
            } => {
                return Ok(error_outcome(options.provider, interview_diagnostics));
            }
        }
    }

    if interview && let Some(region) = &controls.region {
        ir.meta.region = region.trim().to_string();
    }
    let provider = ir.meta.provider;
    let credential_errors = crate::secret_detection::protect(
        &mut ir,
        if from_spec {
            DiagnosticStage::Spec
        } else {
            DiagnosticStage::Normalize
        },
    );
    if !credential_errors.is_empty() {
        return Ok(error_outcome(Some(provider), credential_errors));
    }

    if from_spec {
        diagnostics.extend(crate::validation::spec_cycle_warnings(&ir));
    }

    let loaded_settings = match crate::settings::load(
        options.out_dir,
        controls.settings.as_deref(),
        controls.previous_out.as_deref(),
    ) {
        Ok(settings) => settings,
        Err(message) => {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
    };
    if let Some(loaded) = &loaded_settings {
        let settings = &loaded.settings;
        if settings.provider != provider {
            diagnostics.push(Diagnostic::error(
                DiagnosticStage::Write,
                format!(
                    "{} is for provider {}, but this generation targets {}; move or update the settings file, or generate into a new output directory",
                    crate::settings::SETTINGS,
                    settings.provider.as_str(),
                    provider.as_str()
                ),
            ));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
        if controls.region.is_none()
            && let Some(region) = &settings.region
        {
            diagnostics.retain(|diagnostic| {
                !(diagnostic.stage == DiagnosticStage::Spec
                    && diagnostic
                        .message
                        .contains("was replaced by the destination default"))
            });
            if from_spec && original_provider != provider {
                diagnostics.push(Diagnostic::warning(
                    DiagnosticStage::Spec,
                    format!(
                        "provider changed from {} to {}; using region {:?} from {}",
                        original_provider.as_str(),
                        provider.as_str(),
                        region,
                        crate::settings::SETTINGS
                    ),
                ));
            }
            ir.meta.region = region.trim().to_string();
        }
        if let Err(message) = settings.apply_database_identities(&mut ir) {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Render, message));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
    }
    if provider != ProviderId::Aws {
        let mut errors = Vec::new();
        for (index, unit) in ir.compute.iter().enumerate() {
            if let Some(target) = unit.target {
                let target = match target {
                    crate::ir::ComputeTarget::Fargate => "fargate",
                    crate::ir::ComputeTarget::Apprunner => "apprunner",
                    crate::ir::ComputeTarget::Ec2 => "ec2",
                };
                errors.push(Diagnostic::error(
                    if from_spec {
                        DiagnosticStage::Spec
                    } else {
                        DiagnosticStage::Render
                    },
                    format!(
                        "compute.{index}.target: {target} is an AWS-specific target and is not supported by {}; remove the target to use the default runtime for {}",
                        provider.as_str(),
                        provider.as_str()
                    ),
                ));
            }
        }
        if !errors.is_empty() {
            diagnostics.extend(errors);
            return Ok(error_outcome(Some(provider), diagnostics));
        }
    }

    let previous = match crate::write::previous_deployment(options.out_dir) {
        Ok(previous) => previous,
        Err(message) => {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
    };
    let conflict = crate::write::provider_conflict(&previous, provider);
    if let Some(message) = &conflict {
        if !controls.allow_provider_change && !options.preview {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message.clone()));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
        if controls.allow_provider_change {
            diagnostics.push(Diagnostic::manual_requirement(
                DiagnosticStage::Write,
                format!(
                    "provider change approved for this output directory; use separate Terraform state for {} and review custom Terraform files before planning",
                    provider.as_str()
                ),
            ));
        } else {
            diagnostics.push(Diagnostic::manual_requirement(
                DiagnosticStage::Write,
                message.clone(),
            ));
        }
    }

    let source = if let Some(source_dir) = &controls.previous_out {
        if previous.exists {
            diagnostics.push(Diagnostic::error(
                DiagnosticStage::Write,
                "--previous-out (MCP: previousOut) requires a new output directory; the destination already contains a DoDeploy deployment",
            ));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
        match crate::write::previous_deployment(source_dir) {
            Ok(source) if source.exists => {
                if source.providers.len() != 1 || !source.providers.contains(provider.as_str()) {
                    diagnostics.push(Diagnostic::error(
                        DiagnosticStage::Write,
                        format!(
                            "previous output directory {source_dir} does not contain a deployment for {}",
                            provider.as_str()
                        ),
                    ));
                    return Ok(error_outcome(Some(provider), diagnostics));
                }
                Some(source)
            }
            Ok(_) => {
                diagnostics.push(Diagnostic::error(
                    DiagnosticStage::Write,
                    format!(
                        "previous output directory {source_dir} contains no DoDeploy deployment"
                    ),
                ));
                return Ok(error_outcome(Some(provider), diagnostics));
            }
            Err(message) => {
                diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
                return Ok(error_outcome(Some(provider), diagnostics));
            }
        }
    } else {
        None
    };

    let credential_source = source.as_ref().unwrap_or(&previous);
    let prior_mappings = if !credential_source.exists || (source.is_none() && conflict.is_some()) {
        Ok(None)
    } else if let Some(mappings) = &credential_source.metadata.password_variables {
        Ok(Some(mappings.clone()))
    } else {
        crate::credentials::recover(provider, &credential_source.files, &ir).map(Some)
    };
    let prior_mappings = match prior_mappings {
        Ok(mappings) => mappings,
        Err(message) => {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
    };
    let mut mappings = crate::credentials::allocate(provider, &ir, prior_mappings.as_ref());
    if let Some(loaded) = &loaded_settings {
        match loaded.settings.apply_passwords(&ir, &mut mappings) {
            Ok(changes) => diagnostics.extend(changes),
            Err(message) => {
                diagnostics.push(Diagnostic::error(DiagnosticStage::Render, message));
                return Ok(error_outcome(Some(provider), diagnostics));
            }
        }
    }

    let recommendations = providers::recommendations(provider, &ir);
    let mut rendered = crate::credentials::with_mappings(provider, mappings.clone(), || {
        providers::render(provider, &ir)
    });
    diagnostics.extend(rendered.diagnostics);
    crate::deferred::deduplicate_diagnostics(&mut diagnostics);

    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
    {
        return Ok(error_outcome(Some(provider), diagnostics));
    }

    crate::deferred::add_registry_outputs(&mut rendered.files);
    if let Some(loaded) = &loaded_settings {
        match loaded.settings.apply(&mut rendered.files) {
            Ok(changes) => {
                loaded
                    .settings
                    .remove_resolved_backend_diagnostics(&mut diagnostics);
                diagnostics.extend(changes);
            }
            Err(message) => {
                diagnostics.push(Diagnostic::error(DiagnosticStage::Render, message));
                return Ok(error_outcome(Some(provider), diagnostics));
            }
        }
    }
    if let Err(message) = crate::credentials::verify(provider, &ir, &rendered.files, &mappings) {
        diagnostics.push(Diagnostic::error(DiagnosticStage::Render, message));
        return Ok(error_outcome(Some(provider), diagnostics));
    }

    let comparison = source.as_ref().unwrap_or(&previous);
    let comparison_dir = controls.previous_out.as_deref().unwrap_or(options.out_dir);
    match crate::regeneration::diagnostics(comparison_dir, comparison, &ir, &rendered.files) {
        Ok(changes) => diagnostics.extend(changes),
        Err(message) => {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
            return Ok(error_outcome(Some(provider), diagnostics));
        }
    }

    let context = WriteContext {
        metadata: DeploymentMetadata {
            provider: Some(provider),
            budget: Some(ir.meta.budget),
            region: Some(ir.meta.region.clone()),
            generator_version: Some(env!("CARGO_PKG_VERSION").to_string()),
            password_variables: Some(mappings),
        },
        previous: &previous,
        allow_provider_change: controls.allow_provider_change,
        settings_copy: loaded_settings
            .as_ref()
            .and_then(|loaded| loaded.copy.clone()),
    };

    if options.preview {
        if let Err(message) =
            crate::write::preview_destination(options.out_dir, &rendered.files, &context)
            && !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message == message)
        {
            diagnostics.push(Diagnostic::manual_requirement(
                DiagnosticStage::Write,
                format!("destination conflict: {message}"),
            ));
        }
        match crate::regeneration::preview_diffs(options.out_dir, &previous, &rendered.files) {
            Ok(diffs) => diagnostics.extend(diffs),
            Err(message) => {
                if !diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.message.contains(&message))
                {
                    diagnostics.push(Diagnostic::manual_requirement(
                        DiagnosticStage::Write,
                        format!("destination conflict: {message}"),
                    ));
                }
            }
        }
    }

    crate::deferred::deduplicate_diagnostics(&mut diagnostics);
    let mut deferred = crate::deferred::collect(
        &ir,
        provider,
        &rendered.files,
        &diagnostics,
        controls.strict_production,
    );
    if loaded_settings
        .as_ref()
        .and_then(|loaded| loaded.settings.backend.as_ref())
        .is_some_and(crate::settings::Backend::complete)
    {
        deferred.retain(|item| {
            item != "# TODO(dodeploy): configure the partial Terraform backend with encrypted, access-controlled state and state locking"
        });
    }

    if options.preview {
        return Ok(GenerateOutcome::Success {
            provider,
            files_written: Vec::new(),
            preview: Some(rendered.files),
            diagnostics,
            recommendations,
            deferred,
        });
    }

    let files_written =
        match write_deployment(options.out_dir, &rendered.files, controls.force, &context) {
            Ok(written) => written,
            Err(message) => {
                diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
                return Ok(error_outcome(Some(provider), diagnostics));
            }
        };

    Ok(GenerateOutcome::Success {
        provider,
        files_written,
        preview: None,
        diagnostics,
        recommendations,
        deferred,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Budget, ProviderId};

    #[test]
    fn spec_defaults_override_preview_and_do_not_write() {
        let dir = std::env::temp_dir().join(format!(
            "dodeploy-spec-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let spec_path = dir.join("app.json");
        fs::write(
            &spec_path,
            r#"{"meta":{"name":"demo"},"compute":[{"name":"api","source":"compose","kind":"web","image":"nginx:latest"}]}"#,
        )
        .unwrap();
        let out_dir = dir.join("out");
        let options = GenerateOptions {
            compose_path: None,
            spec_path: Some(spec_path.to_str().unwrap()),
            provider: Some(ProviderId::Aws),
            budget: Some(Budget::Balanced),
            project_name: None,
            out_dir: out_dir.to_str().unwrap(),
            interview: false,
            preview: true,
        };
        match generate_project(&options) {
            GenerateOutcome::Success {
                provider,
                files_written,
                preview,
                deferred,
                ..
            } => {
                assert_eq!(provider, ProviderId::Aws);
                assert!(files_written.is_empty());
                let preview = preview.expect("preview files");
                assert!(!preview.is_empty());
                assert!(!out_dir.exists(), "preview must not create the output dir");
                assert!(!deferred.iter().any(|line| !line.contains("TODO(dodeploy)")));
            }
            GenerateOutcome::Error { diagnostics, .. } => {
                panic!("expected preview success, got {diagnostics:?}")
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dodeploy-{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn spec_provider_selects_default_region_and_preserves_explicit_region() {
        let dir = temp_dir("spec-region");
        let out_dir = dir.join("out");
        for (provider, expected_region) in [("gcp", "us-central1"), ("azure", "eastus")] {
            let spec_path = dir.join(format!("{provider}.json"));
            fs::write(
                &spec_path,
                format!(
                    r#"{{"meta":{{"name":"demo","provider":"{provider}"}},"compute":[{{"name":"api","source":"compose","kind":"web","image":"nginx:latest"}}]}}"#
                ),
            )
            .unwrap();
            let options = GenerateOptions {
                compose_path: None,
                spec_path: Some(spec_path.to_str().unwrap()),
                provider: None,
                budget: None,
                project_name: None,
                out_dir: out_dir.to_str().unwrap(),
                interview: false,
                preview: true,
            };
            match generate_project(&options) {
                GenerateOutcome::Success { preview, .. } => {
                    let preview = preview.expect("preview files");
                    assert!(
                        preview["variables.tf"]
                            .contains(&format!("default = \"{expected_region}\"")),
                        "{}",
                        preview["variables.tf"]
                    );
                    assert!(!preview["variables.tf"].contains("us-east-1"));
                }
                GenerateOutcome::Error { diagnostics, .. } => {
                    panic!("expected success, got {diagnostics:?}")
                }
            }
        }

        let explicit_spec = dir.join("explicit.json");
        fs::write(
            &explicit_spec,
            r#"{"meta":{"name":"demo","provider":"gcp","region":"europe-west1"},"compute":[{"name":"api","source":"compose","kind":"web","image":"nginx:latest"}]}"#,
        )
        .unwrap();
        let options = GenerateOptions {
            compose_path: None,
            spec_path: Some(explicit_spec.to_str().unwrap()),
            provider: None,
            budget: None,
            project_name: None,
            out_dir: out_dir.to_str().unwrap(),
            interview: false,
            preview: true,
        };
        match generate_project(&options) {
            GenerateOutcome::Success { preview, .. } => {
                let preview = preview.expect("preview files");
                assert!(
                    preview["variables.tf"].contains("default = \"europe-west1\""),
                    "{}",
                    preview["variables.tf"]
                );
                assert!(!preview["variables.tf"].contains("us-central1"));
            }
            GenerateOutcome::Error { diagnostics, .. } => {
                panic!("expected success, got {diagnostics:?}")
            }
        }
        assert!(!out_dir.exists(), "preview must not create the output dir");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compose_non_interactive_applies_provider_default_region() {
        let dir = temp_dir("compose-region");
        let compose_path = dir.join("compose.yaml");
        let out_dir = dir.join("out");
        fs::write(
            &compose_path,
            "services:\n  api:\n    image: nginx:1.27\n    ports:\n      - \"8080:80\"\n",
        )
        .unwrap();
        let options = GenerateOptions {
            compose_path: Some(compose_path.to_str().unwrap()),
            spec_path: None,
            provider: Some(ProviderId::Azure),
            budget: None,
            project_name: None,
            out_dir: out_dir.to_str().unwrap(),
            interview: false,
            preview: true,
        };
        match generate_project(&options) {
            GenerateOutcome::Success {
                provider, preview, ..
            } => {
                assert_eq!(provider, ProviderId::Azure);
                let preview = preview.expect("preview files");
                assert!(
                    preview["variables.tf"].contains("default = \"eastus\""),
                    "{}",
                    preview["variables.tf"]
                );
                assert!(!preview["variables.tf"].contains("us-east-1"));
            }
            GenerateOutcome::Error { diagnostics, .. } => {
                panic!("expected success, got {diagnostics:?}")
            }
        }
        assert!(!out_dir.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn spec_validation_rejects_invalid_ir_before_render_or_write() {
        let dir = temp_dir("spec-validation");
        let spec_path = dir.join("invalid.json");
        let out_dir = dir.join("out");
        fs::write(
            &spec_path,
            r#"{"meta":{"name":"demo","provider":"gcp"},"compute":[{"name":"","source":"compose","kind":"web","ports":[{"container":0}]}],"network":{"vpcCidr":"999.0.0.0/16","availabilityZones":2,"publicIngress":false,"loadBalancer":"none","serviceDiscovery":false,"securityGroupRules":[]}}"#,
        )
        .unwrap();
        let options = GenerateOptions {
            compose_path: None,
            spec_path: Some(spec_path.to_str().unwrap()),
            provider: None,
            budget: None,
            project_name: None,
            out_dir: out_dir.to_str().unwrap(),
            interview: false,
            preview: false,
        };
        match generate_project(&options) {
            GenerateOutcome::Error {
                provider,
                diagnostics,
            } => {
                assert_eq!(provider, Some(ProviderId::Gcp));
                assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
                assert!(
                    diagnostics
                        .iter()
                        .all(|diagnostic| diagnostic.stage == DiagnosticStage::Spec
                            && diagnostic.severity == DiagnosticSeverity::Error),
                    "{diagnostics:?}"
                );
                let messages: Vec<&str> = diagnostics.iter().map(|d| d.message.as_str()).collect();
                assert!(messages.contains(&"compute.0.name: must not be empty"));
                assert!(
                    messages.contains(&"compute.0.ports.0.container: must be between 1 and 65535")
                );
                assert!(
                    messages
                        .contains(&"network.vpcCidr: must be a valid IPv4 CIDR, e.g. 10.0.0.0/16")
                );
            }
            GenerateOutcome::Success { .. } => panic!("expected validation error"),
        }
        assert!(!out_dir.exists(), "validation error must not write files");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn spec_validation_error_uses_cli_provider_override_when_known() {
        let dir = temp_dir("spec-validation-provider");
        let spec_path = dir.join("invalid.json");
        fs::write(
            &spec_path,
            r#"{"meta":{"name":"demo","provider":"gcp"},"compute":[{"name":"","source":"compose","kind":"web"}]}"#,
        )
        .unwrap();
        let options = GenerateOptions {
            compose_path: None,
            spec_path: Some(spec_path.to_str().unwrap()),
            provider: Some(ProviderId::Aws),
            budget: None,
            project_name: None,
            out_dir: "unused",
            interview: false,
            preview: true,
        };
        match generate_project(&options) {
            GenerateOutcome::Error {
                provider,
                diagnostics,
            } => {
                assert_eq!(provider, Some(ProviderId::Aws));
                assert_eq!(diagnostics.len(), 1);
                assert_eq!(diagnostics[0].stage, DiagnosticStage::Spec);
                assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
                assert_eq!(diagnostics[0].message, "compute.0.name: must not be empty");
            }
            GenerateOutcome::Success { .. } => panic!("expected validation error"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
