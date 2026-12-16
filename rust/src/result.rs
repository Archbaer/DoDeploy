use serde::Serialize;

use crate::ir::{Diagnostic, DiagnosticSeverity, DiagnosticStage, ProviderId, Recommendation};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandDiagnostic {
    pub code: String,
    pub stage: String,
    pub severity: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

impl CommandDiagnostic {
    pub fn new(code: &str, stage: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            stage: stage.to_string(),
            severity: "error".to_string(),
            message: message.into(),
            location: None,
        }
    }

    pub fn from_diagnostic(diagnostic: &Diagnostic) -> Self {
        let code = diagnostic
            .rule_id
            .as_ref()
            .map(|id| format!("rule.{id}"))
            .unwrap_or_else(|| diagnostic_code(diagnostic.stage).to_string());
        Self {
            code,
            stage: stage_str(diagnostic.stage).to_string(),
            severity: severity_str(diagnostic.severity).to_string(),
            message: diagnostic.message.clone(),
            location: None,
        }
    }
}

fn diagnostic_code(stage: DiagnosticStage) -> &'static str {
    match stage {
        DiagnosticStage::Compose
        | DiagnosticStage::Spec
        | DiagnosticStage::Parse
        | DiagnosticStage::Normalize => "input.invalid",
        DiagnosticStage::Write => "output.write_failed",
        DiagnosticStage::Render => "render.failed",
        DiagnosticStage::Interview => "interview.failed",
        DiagnosticStage::Rules => "rules.failed",
    }
}

fn stage_str(stage: DiagnosticStage) -> &'static str {
    match stage {
        DiagnosticStage::Compose => "compose",
        DiagnosticStage::Spec => "spec",
        DiagnosticStage::Parse => "parse",
        DiagnosticStage::Normalize => "normalize",
        DiagnosticStage::Rules => "rules",
        DiagnosticStage::Interview => "interview",
        DiagnosticStage::Render => "render",
        DiagnosticStage::Write => "write",
    }
}

fn severity_str(severity: DiagnosticSeverity) -> &'static str {
    match severity {
        DiagnosticSeverity::Info => "info",
        DiagnosticSeverity::Warning => "warning",
        DiagnosticSeverity::Error => "error",
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandCheck {
    pub id: String,
    pub label: String,
    pub ok: bool,
    pub critical: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandStatus {
    Success,
    Deferred,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    pub schema_version: String,
    pub command: String,
    pub status: CommandStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderId>,
    pub diagnostics: Vec<CommandDiagnostic>,
    pub recommendations: Vec<Recommendation>,
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<indexmap::IndexMap<String, String>>,
    pub deferred: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<CommandCheck>>,
}

impl CommandResult {
    pub fn new(command: &str, status: CommandStatus) -> Self {
        Self {
            schema_version: "1.0".to_string(),
            command: command.to_string(),
            status,
            provider: None,
            diagnostics: Vec::new(),
            recommendations: Vec::new(),
            files: Vec::new(),
            preview: None,
            deferred: Vec::new(),
            checks: None,
        }
    }

    pub fn with_provider(mut self, provider: Option<ProviderId>) -> Self {
        self.provider = provider;
        self
    }

    pub fn with_diagnostics(mut self, diagnostics: Vec<CommandDiagnostic>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("command result serializes")
    }
}

pub fn cmd_diagnostic(stage: &str, message: impl Into<String>, code: &str) -> CommandDiagnostic {
    CommandDiagnostic::new(code, stage, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_envelope_in_contract_order() {
        let mut result = CommandResult::new("analyze", CommandStatus::Error)
            .with_provider(None)
            .with_diagnostics(vec![cmd_diagnostic("input", "bad", "provider.unknown")]);
        result.recommendations.clear();
        assert_eq!(
            result.to_json(),
            r#"{"schemaVersion":"1.0","command":"analyze","status":"error","diagnostics":[{"code":"provider.unknown","stage":"input","severity":"error","message":"bad"}],"recommendations":[],"files":[],"deferred":[]}"#
        );
    }

    #[test]
    fn maps_diagnostic_codes() {
        let diagnostic = Diagnostic::error(DiagnosticStage::Render, "boom");
        let mapped = CommandDiagnostic::from_diagnostic(&diagnostic);
        assert_eq!(mapped.code, "render.failed");
        assert_eq!(mapped.stage, "render");
        assert_eq!(mapped.severity, "error");
    }

    #[test]
    fn maps_spec_validation_diagnostics_to_input_invalid() {
        let diagnostic = Diagnostic::error(DiagnosticStage::Spec, "meta.name: must not be empty");
        let mapped = CommandDiagnostic::from_diagnostic(&diagnostic);
        assert_eq!(mapped.code, "input.invalid");
        assert_eq!(mapped.stage, "spec");
        assert_eq!(mapped.severity, "error");
        assert_eq!(mapped.message, "meta.name: must not be empty");
    }
}
