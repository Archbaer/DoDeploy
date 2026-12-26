use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::capabilities;
use crate::doctor::run_doctor;
use crate::generate::{GenerateOptions, GenerateOutcome};
use crate::ir::{Budget, Diagnostic, ProviderId};
use crate::providers;
use crate::result::{CommandDiagnostic, CommandResult, CommandStatus, cmd_diagnostic};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[DEFAULT_PROTOCOL_VERSION];
const CAPABILITIES_URI: &str = "dodeploy://capabilities";
const DEFAULT_OUT: &str = "dodeploy-infra";

/// Run the MCP server over stdin/stdout, one newline-delimited JSON-RPC message per line.
pub fn serve() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let _ = serve_stream(stdin.lock(), stdout.lock());
}

fn serve_stream<R: BufRead, W: Write>(mut input: R, mut out: W) -> io::Result<()> {
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        if input.read_until(b'\n', &mut buffer)? == 0 {
            return Ok(());
        }
        if let Some(response) = handle_line_bytes(&buffer) {
            writeln!(out, "{response}")?;
        }
        out.flush()?;
    }
}

fn handle_line_bytes(line: &[u8]) -> Option<String> {
    match std::str::from_utf8(line) {
        Ok(text) => handle_message(text),
        Err(_) => Some(error_response(Value::Null, -32700, "Parse error")),
    }
}

/// Handle one incoming JSON-RPC line. Returns `None` for notifications.
pub fn handle_message(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(_) => return Some(error_response(Value::Null, -32700, "Parse error")),
    };
    let Some(obj) = value.as_object() else {
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    };
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(error_response(request_id(obj), -32600, "Invalid Request"));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(error_response(request_id(obj), -32600, "Invalid Request"));
    };
    let Some(raw_id) = obj.get("id") else {
        // Notifications (including notifications/initialized) never receive a response.
        return None;
    };
    if !(raw_id.is_null() || raw_id.is_string() || raw_id.is_number()) {
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    }
    let id = raw_id.clone();
    let params = match obj.get("params") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => return Some(error_response(id, -32602, "Invalid params")),
    };
    match dispatch(method, params) {
        Ok(result) => Some(ok_response(id, result)),
        Err((code, message)) => Some(error_response(id, code, &message)),
    }
}

fn request_id(obj: &Map<String, Value>) -> Value {
    match obj.get("id") {
        Some(value) if value.is_string() || value.is_number() || value.is_null() => value.clone(),
        _ => Value::Null,
    }
}

fn encode(value: Value) -> String {
    serde_json::to_string(&value).expect("JSON-RPC response serializes")
}

fn ok_response(id: Value, result: Value) -> String {
    encode(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn error_response(id: Value, code: i64, message: &str) -> String {
    encode(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message},
    }))
}

fn dispatch(method: &str, params: Option<&Map<String, Value>>) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let protocol_version = match params.and_then(|map| map.get("protocolVersion")) {
                None => DEFAULT_PROTOCOL_VERSION,
                Some(Value::String(version))
                    if SUPPORTED_PROTOCOL_VERSIONS.contains(&version.as_str()) =>
                {
                    version.as_str()
                }
                Some(Value::String(_)) => DEFAULT_PROTOCOL_VERSION,
                Some(_) => {
                    return Err((
                        -32602,
                        "Invalid params: protocolVersion must be a string".to_string(),
                    ));
                }
            };
            Ok(json!({
                "protocolVersion": protocol_version,
                "capabilities": {"tools": {}, "resources": {}},
                "serverInfo": {"name": "dodeploy", "version": env!("CARGO_PKG_VERSION")},
            }))
        }
        "notifications/initialized" => Ok(Value::Null),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => call_tool(params),
        "resources/list" => Ok(json!({"resources": [resource_definition()]})),
        "resources/read" => read_resource(params),
        _ => Err((-32601, "Method not found".to_string())),
    }
}

fn tool_definitions() -> Value {
    let mut tools = json!([
        {
            "name": "dodeploy_capabilities",
            "description": "Return DoDeploy's provider, option, and command capability manifest.",
            "inputSchema": {"type": "object", "properties": {}},
        },
        {
            "name": "dodeploy_analyze",
            "description": "Analyze a Docker Compose file and return findings and provider recommendations.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path to docker-compose.yaml"},
                    "provider": {
                        "type": "string",
                        "enum": ["aws", "gcp", "azure"],
                        "default": "aws",
                    },
                },
                "required": ["path"],
            },
        },
        {
            "name": "dodeploy_generate",
            "description": "Generate Terraform from a Compose file or ProjectIR spec; previews by default and writes only when `out` is provided.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Path to docker-compose.yaml"},
                    "spec": {"type": "object", "description": "ProjectIR JSON object"},
                    "provider": {"type": "string", "enum": ["aws", "gcp", "azure"]},
                    "budget": {"type": "string", "enum": ["cheapest", "balanced", "production"]},
                    "out": {"type": "string", "description": "Output directory (writes files when provided)"},
                    "preview": {"type": "boolean", "description": "Render without writing files"},
                    "force": {"type": "boolean", "description": "Overwrite or remove modified or unmanaged output files when writing"},
                    "allowProviderChange": {"type": "boolean", "description": "Approve replacing an existing output directory with a different cloud provider"},
                    "region": {"type": "string", "description": "Destination cloud region"},
                    "previousOut": {"type": "string", "description": "Existing deployment directory from which to preserve password mappings when generating into a new directory"},
                    "settings": {"type": "string", "description": "Path to persistent upgrade settings JSON; saved to the output directory when writing"},
                    "strictProduction": {"type": "boolean", "description": "Report all manual production requirements and warnings; return an error result if any remain"},
                },
            },
        },
        {
            "name": "dodeploy_doctor",
            "description": "Check the local environment (Terraform CLI, runtime, and optional compose file).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Optional path to docker-compose.yaml"},
                },
            },
        },
    ]);
    if let Some(tools) = tools.as_array_mut() {
        for tool in tools {
            tool["inputSchema"]["additionalProperties"] = Value::Bool(false);
            if let Some(spec) = tool["inputSchema"]["properties"].get_mut("spec") {
                *spec = crate::spec::project_schema();
            }
        }
    }
    tools
}

fn resource_definition() -> Value {
    json!({
        "uri": CAPABILITIES_URI,
        "name": "capabilities",
        "mimeType": "application/json",
        "description": "DoDeploy provider, option, and command capability manifest",
    })
}

fn read_resource(params: Option<&Map<String, Value>>) -> Result<Value, (i64, String)> {
    let params = params.ok_or((-32602, "Invalid params".to_string()))?;
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or((-32602, "Invalid params: uri must be a string".to_string()))?;
    if uri != CAPABILITIES_URI {
        return Err((-32002, format!("Resource not found: {uri}")));
    }
    Ok(json!({
        "contents": [{
            "uri": CAPABILITIES_URI,
            "mimeType": "application/json",
            "text": capabilities::manifest_json(),
        }],
    }))
}

fn call_tool(params: Option<&Map<String, Value>>) -> Result<Value, (i64, String)> {
    let params = params.ok_or((-32602, "Invalid params".to_string()))?;
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "Invalid params: name must be a string".to_string()))?;
    let empty = Map::new();
    let args = match params.get("arguments") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => {
            return Err((
                -32602,
                "Invalid params: arguments must be an object".to_string(),
            ));
        }
    };
    let definitions = tool_definitions();
    if let Some(tool) = definitions
        .as_array()
        .and_then(|tools| tools.iter().find(|tool| tool["name"] == name))
        && let Some(properties) = tool["inputSchema"]["properties"].as_object()
    {
        let mut errors = Vec::new();
        for key in args.keys() {
            if !properties.contains_key(key) {
                let hint = crate::spec::suggestion(key, properties.keys().map(String::as_str))
                    .map(|candidate| format!("; did you mean \"{candidate}\"?"))
                    .unwrap_or_else(|| {
                        let allowed = properties.keys().cloned().collect::<Vec<_>>();
                        if allowed.is_empty() {
                            "; this tool accepts no arguments".to_string()
                        } else {
                            format!("; allowed arguments: {}", allowed.join(", "))
                        }
                    });
                errors.push(format!(
                    "unknown argument {}{hint}",
                    serde_json::to_string(key).unwrap_or_default()
                ));
            }
        }
        if name == "dodeploy_generate"
            && let Some(spec) = args.get("spec")
            && spec.is_object()
        {
            errors.extend(
                crate::spec::unknown_fields(spec)
                    .into_iter()
                    .map(|error| format!("invalid spec JSON: {error}")),
            );
        }
        if !errors.is_empty() {
            let command = name.strip_prefix("dodeploy_").unwrap_or(name);
            return Ok(command_error(
                command,
                None,
                "input",
                errors.join("; "),
                "input.invalid",
            ));
        }
    }
    match name {
        "dodeploy_capabilities" => Ok(text_content(capabilities::manifest_json())),
        "dodeploy_analyze" => Ok(analyze_tool(args)),
        "dodeploy_generate" => Ok(generate_tool(args)),
        "dodeploy_doctor" => Ok(doctor_tool(args)),
        _ => Err((-32602, format!("Invalid params: unknown tool {name}"))),
    }
}

fn text_content(text: String) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}

fn tool_error(text: String) -> Value {
    json!({"isError": true, "content": [{"type": "text", "text": text}]})
}

fn mapped(diagnostics: &[Diagnostic]) -> Vec<CommandDiagnostic> {
    diagnostics
        .iter()
        .map(CommandDiagnostic::from_diagnostic)
        .collect()
}

fn command_error(
    command: &str,
    provider: Option<ProviderId>,
    stage: &str,
    message: impl Into<String>,
    code: &str,
) -> Value {
    let result = CommandResult::new(command, CommandStatus::Error)
        .with_provider(provider)
        .with_diagnostics(vec![cmd_diagnostic(stage, message, code)]);
    tool_error(result.to_json())
}

fn string_arg<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn analyze_tool(args: &Map<String, Value>) -> Value {
    let path = match string_arg(args, "path") {
        Ok(Some(path)) => path,
        Ok(None) => {
            return command_error(
                "analyze",
                None,
                "input",
                "analyze: pass a compose file path (or use `dodeploy generate` without one)",
                "input.required",
            );
        }
        Err(message) => return command_error("analyze", None, "input", message, "input.invalid"),
    };
    let provider_raw = match string_arg(args, "provider") {
        Ok(Some(raw)) => raw,
        Ok(None) => "aws",
        Err(message) => return command_error("analyze", None, "input", message, "input.invalid"),
    };
    let Some(provider) = ProviderId::parse(provider_raw) else {
        let message = format!("unknown provider: {provider_raw} (expected aws|gcp|azure)");
        return command_error("analyze", None, "input", message, "provider.unknown");
    };
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(_) => {
            let message = format!("cannot read compose file: {path}");
            return command_error(
                "analyze",
                Some(provider),
                "compose",
                message,
                "input.unreadable",
            );
        }
    };
    let normalized = match crate::compose::normalize_source_at(Path::new(path), &content) {
        Ok(normalized) => normalized,
        Err(diagnostics) => {
            let result = CommandResult::new("analyze", CommandStatus::Error)
                .with_provider(Some(provider))
                .with_diagnostics(mapped(&diagnostics));
            return tool_error(result.to_json());
        }
    };
    let mut analyzed = normalized.ir.clone();
    analyzed.meta.provider = provider;
    if provider != ProviderId::Aws && analyzed.meta.region == "us-east-1" {
        analyzed.meta.region = match provider {
            ProviderId::Gcp => "us-central1",
            ProviderId::Azure => "eastus",
            ProviderId::Aws => "us-east-1",
        }
        .to_string();
    }
    let errors = crate::validation::errors(provider, &analyzed);
    if !errors.is_empty() {
        let result = CommandResult::new("analyze", CommandStatus::Error)
            .with_provider(Some(provider))
            .with_diagnostics(mapped(&errors));
        return tool_error(result.to_json());
    }
    let recommendations = providers::recommendations(provider, &normalized.ir);
    let mut result = CommandResult::new("analyze", CommandStatus::Success)
        .with_provider(Some(provider))
        .with_diagnostics(mapped(&normalized.diagnostics));
    result.recommendations = recommendations;
    text_content(result.to_json())
}

struct TempSpec {
    _file: tempfile::NamedTempFile,
    path: String,
}

impl TempSpec {
    fn path(&self) -> &str {
        &self.path
    }
}

fn utf8_path(path: &Path) -> io::Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("temporary spec path is not valid UTF-8: {}", path.display()),
        )
    })
}

fn write_temp_spec(content: &str) -> io::Result<TempSpec> {
    let mut file = tempfile::NamedTempFile::new()?;
    let path = utf8_path(file.path())?;
    file.write_all(content.as_bytes())?;
    file.flush()?;
    Ok(TempSpec { _file: file, path })
}

fn generate_tool(args: &Map<String, Value>) -> Value {
    let provider_arg = match string_arg(args, "provider") {
        Ok(Some(raw)) => match ProviderId::parse(raw) {
            Some(provider) => Some(provider),
            None => {
                let message = format!("unknown provider: {raw} (expected aws|gcp|azure)");
                return command_error("generate", None, "input", message, "provider.unknown");
            }
        },
        Ok(None) => None,
        Err(message) => return command_error("generate", None, "input", message, "input.invalid"),
    };
    let budget = match string_arg(args, "budget") {
        Ok(Some(raw)) => match Budget::parse(raw) {
            Some(budget) => Some(budget),
            None => {
                let message =
                    format!("unknown budget: {raw} (expected cheapest|balanced|production)");
                return command_error("generate", None, "input", message, "budget.unknown");
            }
        },
        Ok(None) => None,
        Err(message) => return command_error("generate", None, "input", message, "input.invalid"),
    };
    let path = match string_arg(args, "path") {
        Ok(path) => path,
        Err(message) => {
            return command_error("generate", provider_arg, "input", message, "input.invalid");
        }
    };
    let spec = match args.get("spec") {
        None | Some(Value::Null) => None,
        Some(value) if value.is_object() => Some(value),
        Some(_) => {
            return command_error(
                "generate",
                provider_arg,
                "input",
                "spec must be a JSON object matching ProjectIR",
                "input.invalid",
            );
        }
    };
    let out = match string_arg(args, "out") {
        Ok(out) => out,
        Err(message) => {
            return command_error("generate", provider_arg, "input", message, "input.invalid");
        }
    };
    if let Some(out) = out
        && out.trim().is_empty()
    {
        return command_error(
            "generate",
            provider_arg,
            "input",
            "out must not be empty",
            "input.invalid",
        );
    }
    let preview_arg = match args.get("preview") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => {
            return command_error(
                "generate",
                provider_arg,
                "input",
                "preview must be a boolean",
                "input.invalid",
            );
        }
    };

    let mut controls = crate::generate::GenerationControls::default();
    for (key, target) in [
        ("force", &mut controls.force),
        ("strictProduction", &mut controls.strict_production),
        ("allowProviderChange", &mut controls.allow_provider_change),
    ] {
        match args.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Bool(value)) => *target = *value,
            Some(_) => {
                return command_error(
                    "generate",
                    provider_arg,
                    "input",
                    format!("{key} must be a boolean"),
                    "input.invalid",
                );
            }
        }
    }

    for (key, target) in [
        ("region", &mut controls.region),
        ("previousOut", &mut controls.previous_out),
        ("settings", &mut controls.settings),
    ] {
        match string_arg(args, key) {
            Ok(Some(value)) if value.trim().is_empty() => {
                return command_error(
                    "generate",
                    provider_arg,
                    "input",
                    format!("{key} must not be empty"),
                    "input.invalid",
                );
            }
            Ok(value) => *target = value.map(str::to_string),
            Err(message) => {
                return command_error("generate", provider_arg, "input", message, "input.invalid");
            }
        }
    }

    if path.is_none() && spec.is_none() {
        return command_error(
            "generate",
            provider_arg,
            "input",
            "generate: pass either a compose path or a spec object",
            "input.required",
        );
    }
    if path.is_some() && spec.is_some() {
        return command_error(
            "generate",
            provider_arg,
            "input",
            "cannot use a compose path together with spec",
            "input.invalid",
        );
    }

    let provider = match provider_arg {
        Some(provider) => Some(provider),
        None if spec.is_some() => None,
        None => Some(ProviderId::Aws),
    };
    let out_dir = out.unwrap_or(DEFAULT_OUT);
    let preview = preview_arg == Some(true) || out.is_none();

    let spec_path = match spec {
        Some(value) => {
            let content = match serde_json::to_string(value) {
                Ok(content) => content,
                Err(error) => {
                    return command_error(
                        "generate",
                        provider,
                        "spec",
                        format!("invalid spec JSON: {error}"),
                        "input.invalid",
                    );
                }
            };
            match write_temp_spec(&content) {
                Ok(spec_file) => Some(spec_file),
                Err(error) => {
                    return command_error(
                        "generate",
                        provider,
                        "spec",
                        format!("cannot prepare spec: {error}"),
                        "input.invalid",
                    );
                }
            }
        }
        None => None,
    };
    let options = GenerateOptions {
        compose_path: path,
        spec_path: spec_path.as_ref().map(TempSpec::path),
        provider,
        budget,
        project_name: None,
        out_dir,
        interview: false,
        preview,
    };
    let outcome =
        match crate::generate::generate_project_with_controls(&options, None, controls.clone()) {
            crate::generate::GenerateDriverOutcome::Outcome(outcome) => outcome,
            crate::generate::GenerateDriverOutcome::Cancelled(message) => {
                return command_error(
                    "generate",
                    provider,
                    "interview",
                    message,
                    "interview.failed",
                );
            }
        };
    drop(spec_path);

    match outcome {
        GenerateOutcome::Success {
            provider: effective_provider,
            files_written,
            preview: preview_files,
            diagnostics,
            recommendations,
            deferred,
        } => {
            let status = if deferred.is_empty() {
                CommandStatus::Success
            } else {
                CommandStatus::Deferred
            };
            let files = match &preview_files {
                Some(files) => files.keys().cloned().collect(),
                None => files_written,
            };
            let mut result =
                CommandResult::new("generate", status).with_provider(Some(effective_provider));
            result.diagnostics = mapped(&diagnostics);
            result.recommendations = recommendations;
            result.files = files;
            result.preview = preview_files;
            let strict_failed = controls.strict_production && !deferred.is_empty();
            result.deferred = deferred;
            if strict_failed {
                tool_error(result.to_json())
            } else {
                text_content(result.to_json())
            }
        }
        GenerateOutcome::Error {
            diagnostics,
            provider: _,
        } => {
            let result = CommandResult::new("generate", CommandStatus::Error)
                .with_provider(provider)
                .with_diagnostics(mapped(&diagnostics));
            tool_error(result.to_json())
        }
    }
}

fn doctor_tool(args: &Map<String, Value>) -> Value {
    let path = match string_arg(args, "path") {
        Ok(path) => path,
        Err(message) => return command_error("doctor", None, "input", message, "input.invalid"),
    };
    let checks = run_doctor(path);
    let failed = checks.iter().any(|check| check.critical && !check.ok);
    let mut result = CommandResult::new(
        "doctor",
        if failed {
            CommandStatus::Error
        } else {
            CommandStatus::Success
        },
    );
    result.checks = Some(checks);
    if failed {
        return tool_error(result.to_json());
    }
    text_content(result.to_json())
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn call(request: Value) -> Value {
        let line = serde_json::to_string(&request).unwrap();
        let response = handle_message(&line).expect("response");
        assert!(!response.contains('\n'));
        serde_json::from_str(&response).unwrap()
    }

    fn tool_text(response: &Value) -> Value {
        assert!(
            response.get("error").is_none(),
            "unexpected error: {response}"
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains('\n'));
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn initialize_negotiates_protocol_version() {
        let supported = call(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05"},
        }));
        assert_eq!(supported["jsonrpc"], "2.0");
        assert_eq!(supported["id"], 1);
        assert_eq!(supported["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(supported["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(supported["result"]["capabilities"]["resources"], json!({}));
        assert_eq!(supported["result"]["serverInfo"]["name"], "dodeploy");
        assert_eq!(
            supported["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );

        let unsupported = call(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": {"protocolVersion": "2025-03-26"},
        }));
        assert_eq!(unsupported["result"]["protocolVersion"], "2024-11-05");

        let default = call(json!({
            "jsonrpc": "2.0",
            "id": "init",
            "method": "initialize",
        }));
        assert_eq!(default["id"], "init");
        assert_eq!(default["result"]["protocolVersion"], "2024-11-05");

        let invalid = call(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "initialize",
            "params": {"protocolVersion": 20241105},
        }));
        assert_eq!(invalid["id"], 3);
        assert_eq!(invalid["error"]["code"], -32602);
    }

    #[test]
    fn notifications_get_no_response() {
        assert!(
            handle_message(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none()
        );
        assert!(handle_message(r#"{"jsonrpc":"2.0","method":"unknown/notification"}"#).is_none());
    }

    #[test]
    fn tools_list_exposes_four_tools() {
        let response = call(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        let tools = response["result"]["tools"].as_array().unwrap();
        let names = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "dodeploy_capabilities",
                "dodeploy_analyze",
                "dodeploy_generate",
                "dodeploy_doctor",
            ]
        );
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["inputSchema"]["properties"].is_object());
        }
        let generate = tools
            .iter()
            .find(|tool| tool["name"] == "dodeploy_generate")
            .expect("generate tool");
        assert!(
            generate["inputSchema"]["properties"].get("name").is_none(),
            "unused name parameter must not be advertised"
        );
    }

    #[test]
    fn capabilities_tool_returns_manifest() {
        let response = call(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "dodeploy_capabilities", "arguments": {}},
        }));
        let payload = tool_text(&response);
        assert_eq!(payload["schemaVersion"], "1.0");
        assert_eq!(payload["command"], "capabilities");
        assert!(
            payload["commands"]
                .as_array()
                .unwrap()
                .contains(&json!("mcp"))
        );
    }

    #[test]
    fn analyze_tool_uses_compose_core() {
        let response = call(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "dodeploy_analyze",
                "arguments": {"path": "../tests/compose/fixtures/single-web.yaml"},
            },
        }));
        let payload = tool_text(&response);
        assert_eq!(payload["command"], "analyze");
        assert_eq!(payload["status"], "success");
        assert_eq!(payload["provider"], "aws");
        assert!(payload["diagnostics"].is_array());
        assert!(!payload["recommendations"].as_array().unwrap().is_empty());

        let invalid = call(json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "dodeploy_analyze",
                "arguments": {"path": "../tests/compose/fixtures/single-web.yaml", "provider": "nope"},
            },
        }));
        assert_eq!(invalid["result"]["isError"], true);
        let text = invalid["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(payload["status"], "error");
        assert_eq!(payload["diagnostics"][0]["code"], "provider.unknown");
    }

    #[test]
    fn generate_tool_previews_spec_without_writing() {
        let spec = json!({
            "meta": {"name": "demo"},
            "compute": [{"name": "api", "source": "compose", "kind": "web", "image": "nginx:latest"}],
        });
        let unique = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let out = std::env::temp_dir().join(format!("dodeploy-mcp-preview-{unique}"));
        let out_str = out.to_string_lossy().into_owned();

        let response = call(json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "dodeploy_generate",
                "arguments": {"spec": spec, "out": out_str, "preview": true},
            },
        }));
        let payload = tool_text(&response);
        assert_eq!(payload["command"], "generate");
        assert_eq!(payload["provider"], "aws");
        let preview = payload["preview"].as_object().expect("preview map");
        assert!(!preview.is_empty());
        assert!(
            !out.exists(),
            "preview must not create the output directory"
        );

        let write_response = call(json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "dodeploy_generate",
                "arguments": {"spec": spec, "out": out_str},
            },
        }));
        let written = tool_text(&write_response);
        assert_eq!(written["command"], "generate");
        assert!(written["preview"].is_null());
        let files = written["files"].as_array().unwrap();
        assert!(!files.is_empty());
        for file in files {
            assert!(out.join(file.as_str().unwrap()).is_file());
        }
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn generate_tool_defaults_to_preview_without_out() {
        let spec = json!({
            "meta": {"name": "demo"},
            "compute": [{"name": "api", "source": "compose", "kind": "web", "image": "nginx:latest"}],
        });
        let response = call(json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {"name": "dodeploy_generate", "arguments": {"spec": spec}},
        }));
        let payload = tool_text(&response);
        assert_eq!(payload["status"], "success");
        assert!(
            payload["preview"]
                .as_object()
                .is_some_and(|files| !files.is_empty())
        );
    }

    #[test]
    fn doctor_tool_returns_result_envelope() {
        let response = call(json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "dodeploy_doctor",
                "arguments": {"path": "../tests/compose/fixtures/single-web.yaml"},
            },
        }));
        let payload = tool_text(&response);
        assert_eq!(payload["command"], "doctor");
        assert_eq!(payload["status"], "success");
        let checks = payload["checks"].as_array().unwrap();
        assert!(checks.len() >= 2);
        let compose = checks
            .iter()
            .find(|check| check["id"] == "compose")
            .expect("compose check");
        assert_eq!(compose["ok"], true);
        assert!(compose["label"].is_string());
        assert!(compose["detail"].is_string());
        assert!(compose["critical"].is_boolean());
    }

    #[test]
    fn resources_list_and_read_capabilities() {
        let list = call(json!({"jsonrpc": "2.0", "id": 10, "method": "resources/list"}));
        let resources = list["result"]["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0]["uri"], CAPABILITIES_URI);
        assert_eq!(resources[0]["name"], "capabilities");
        assert_eq!(resources[0]["mimeType"], "application/json");

        let read = call(json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "resources/read",
            "params": {"uri": CAPABILITIES_URI},
        }));
        let contents = read["result"]["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0]["uri"], CAPABILITIES_URI);
        assert_eq!(contents[0]["mimeType"], "application/json");
        let payload: Value = serde_json::from_str(contents[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["command"], "capabilities");

        let unknown = call(json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "resources/read",
            "params": {"uri": "dodeploy://missing"},
        }));
        assert_eq!(unknown["error"]["code"], -32002);
    }

    #[test]
    fn generate_tool_rejects_empty_out() {
        let spec = json!({
            "meta": {"name": "demo"},
            "compute": [{"name": "api", "source": "compose", "kind": "web", "image": "nginx:latest"}],
        });
        for out in ["", "   ", "\t\n"] {
            let response = call(json!({
                "jsonrpc": "2.0",
                "id": 16,
                "method": "tools/call",
                "params": {
                    "name": "dodeploy_generate",
                    "arguments": {"spec": spec, "out": out},
                },
            }));
            assert_eq!(response["result"]["isError"], true);
            let text = response["result"]["content"][0]["text"].as_str().unwrap();
            let payload: Value = serde_json::from_str(text).unwrap();
            assert_eq!(payload["command"], "generate");
            assert_eq!(payload["status"], "error");
            assert_eq!(payload["diagnostics"][0]["code"], "input.invalid");
        }
    }

    #[test]
    fn serve_stream_reports_invalid_utf8_and_continues() {
        let mut input = Vec::new();
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
        input.extend_from_slice(b"\xff\xfe\n");
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n");
        input.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}");
        let mut output = Vec::new();
        serve_stream(io::Cursor::new(input), &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let responses: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(responses.len(), 4);
        assert_eq!(responses[0]["id"], 1);
        assert_eq!(responses[0]["result"], json!({}));
        assert_eq!(responses[1]["id"], Value::Null);
        assert_eq!(responses[1]["error"]["code"], -32700);
        assert_eq!(responses[2]["id"], 2);
        assert_eq!(responses[2]["result"], json!({}));
        assert_eq!(responses[3]["id"], 3);
        assert_eq!(responses[3]["result"], json!({}));

        let invalid = handle_line_bytes(&[0xff, 0xfe]).unwrap();
        let parsed: Value = serde_json::from_str(&invalid).unwrap();
        assert_eq!(parsed["id"], Value::Null);
        assert_eq!(parsed["error"]["code"], -32700);
    }

    #[test]
    fn temp_spec_is_private_and_cleaned_up() {
        let spec = write_temp_spec("{\"meta\":{}}").unwrap();
        let path = Path::new(spec.path()).to_path_buf();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"meta\":{}}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(spec);
        assert!(!path.exists());
    }

    #[test]
    fn temp_spec_is_cleaned_up_on_panic() {
        let spec = write_temp_spec("{}").unwrap();
        let path = Path::new(spec.path()).to_path_buf();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _spec = spec;
            panic!("simulated panic");
        }));
        assert!(result.is_err());
        assert!(!path.exists());
    }

    #[test]
    fn utf8_path_rejects_non_utf8() {
        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            let path = Path::new(OsStr::from_bytes(b"bad-\xff-dir"));
            let error = utf8_path(path).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains("not valid UTF-8"));
        }
    }

    #[test]
    fn protocol_errors_have_standard_codes() {
        let unknown = call(json!({"jsonrpc": "2.0", "id": 13, "method": "nope"}));
        assert_eq!(unknown["id"], 13);
        assert_eq!(unknown["error"]["code"], -32601);

        let parse: Value = serde_json::from_str(&handle_message("{not json").unwrap()).unwrap();
        assert_eq!(parse["id"], Value::Null);
        assert_eq!(parse["error"]["code"], -32700);

        let invalid = call(json!({"jsonrpc": "1.0", "id": 14, "method": "ping"}));
        assert_eq!(invalid["error"]["code"], -32600);

        let params = call(json!({"jsonrpc": "2.0", "id": 15, "method": "tools/call"}));
        assert_eq!(params["error"]["code"], -32602);
    }
}
