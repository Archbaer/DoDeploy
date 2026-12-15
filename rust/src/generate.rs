use std::fs;

use std::io::Read;

use indexmap::IndexMap;

use crate::compose::normalize_source;
use crate::interview::{InterviewDriver, InterviewError, InterviewResult, run_interview};
use crate::ir::{
    Budget, Diagnostic, DiagnosticSeverity, DiagnosticStage, Meta, NetworkIR, ProjectIR,
    ProviderId, Recommendation, Source,
};
use crate::providers;
use crate::write::write_tf_fileset;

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
        diagnostics: Vec<Diagnostic>,
    },
}

/// Outcome of a generation that may have been cancelled by an interactive driver.
pub enum GenerateDriverOutcome {
    Outcome(GenerateOutcome),
    Cancelled(String),
}

fn fail(message: impl Into<String>) -> GenerateOutcome {
    GenerateOutcome::Error {
        diagnostics: vec![Diagnostic::error(DiagnosticStage::Compose, message)],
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
    serde_json::from_str(content).map_err(|error| {
        Diagnostic::error(DiagnosticStage::Spec, format!("invalid spec JSON: {error}"))
    })
}

pub fn generate_project(options: &GenerateOptions<'_>) -> GenerateOutcome {
    match generate_project_with_driver(options, None) {
        GenerateDriverOutcome::Outcome(outcome) => outcome,
        GenerateDriverOutcome::Cancelled(message) => GenerateOutcome::Error {
            diagnostics: vec![Diagnostic::error(DiagnosticStage::Interview, message)],
        },
    }
}

pub fn generate_project_with_driver(
    options: &GenerateOptions<'_>,
    driver: Option<&mut dyn InterviewDriver>,
) -> GenerateDriverOutcome {
    match generate_project_inner(options, driver) {
        Ok(outcome) => GenerateDriverOutcome::Outcome(outcome),
        Err(InterviewError::Cancelled(message)) => GenerateDriverOutcome::Cancelled(message),
        Err(InterviewError::Failed(message)) => {
            GenerateDriverOutcome::Outcome(GenerateOutcome::Error {
                diagnostics: vec![Diagnostic::error(DiagnosticStage::Interview, message)],
            })
        }
    }
}

fn generate_project_inner(
    options: &GenerateOptions<'_>,
    driver: Option<&mut dyn InterviewDriver>,
) -> Result<GenerateOutcome, InterviewError> {
    let mut diagnostics = Vec::new();
    let from_spec = options.spec_path.is_some();
    let interview = options.interview && !from_spec;
    let mut ir = match options.spec_path {
        Some(spec_path) => {
            let content = match read_spec(spec_path) {
                Ok(content) => content,
                Err(diagnostic) => {
                    return Ok(GenerateOutcome::Error {
                        diagnostics: vec![diagnostic],
                    });
                }
            };
            match parse_spec(&content) {
                Ok(ir) => ir,
                Err(diagnostic) => {
                    return Ok(GenerateOutcome::Error {
                        diagnostics: vec![diagnostic],
                    });
                }
            }
        }
        None => match options.compose_path {
            Some(path) => {
                let content = match fs::read_to_string(path) {
                    Ok(content) => content,
                    Err(_) => return Ok(fail(format!("cannot read compose file: {path}"))),
                };
                match normalize_source(&content) {
                    Ok(normalized) => {
                        diagnostics.extend(normalized.diagnostics);
                        normalized.ir
                    }
                    Err(errors) => {
                        if let Some(first) = errors
                            .iter()
                            .find(|diagnostic| diagnostic.stage == DiagnosticStage::Parse)
                        {
                            return Ok(fail(format!("invalid compose file: {}", first.message)));
                        }
                        return Ok(GenerateOutcome::Error {
                            diagnostics: errors,
                        });
                    }
                }
            }
            None => {
                if !interview {
                    return Ok(fail(
                        "no compose file given — drop --no-interview to answer a few questions instead",
                    ));
                }
                let project_name = options.project_name.unwrap_or("app");
                if project_name.trim().is_empty() {
                    return Ok(fail("project name must not be empty — pass --name <name>"));
                }
                ProjectIR {
                    meta: Meta::new(project_name, Source::Interview),
                    compute: Vec::new(),
                    datastores: Vec::new(),
                    storage: Vec::new(),
                    network: NetworkIR::default(),
                }
            }
        },
    };

    if let Some(provider) = options.provider {
        ir.meta.provider = provider;
    } else if !interview && !from_spec {
        return Ok(fail(
            "provider required in non-interactive mode: pass --provider aws|gcp|azure",
        ));
    }

    if let Some(budget) = options.budget {
        ir.meta.budget = budget;
    }

    if interview {
        let Some(driver) = driver else {
            return Ok(fail(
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
                return Ok(GenerateOutcome::Error {
                    diagnostics: interview_diagnostics,
                });
            }
        }
    }

    let provider = ir.meta.provider;
    let recommendations = providers::recommendations(provider, &ir);
    let rendered = providers::render(provider, &ir);
    diagnostics.extend(rendered.diagnostics);

    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
    {
        return Ok(GenerateOutcome::Error { diagnostics });
    }

    let deferred = rendered
        .files
        .values()
        .flat_map(|content| content.split('\n'))
        .filter(|line| line.contains("TODO(dodeploy)"))
        .map(str::trim)
        .map(str::to_string)
        .collect::<Vec<_>>();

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

    let files_written = match write_tf_fileset(options.out_dir, &rendered.files) {
        Ok(written) => written,
        Err(message) => {
            diagnostics.push(Diagnostic::error(DiagnosticStage::Write, message));
            return Ok(GenerateOutcome::Error { diagnostics });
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
            GenerateOutcome::Error { diagnostics } => {
                panic!("expected preview success, got {diagnostics:?}")
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
