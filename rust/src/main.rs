use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{CommandFactory, Parser, Subcommand};

use dodeploy::capabilities;
use dodeploy::compose;
use dodeploy::doctor::run_doctor;
use dodeploy::generate::{GenerateDriverOutcome, GenerateOptions, GenerateOutcome};
use dodeploy::interview::{ClackDriver, NdjsonDriver, result_event_json};
use dodeploy::ir::{Budget, Diagnostic, ProviderId};
use dodeploy::mcp;
use dodeploy::providers;
use dodeploy::result::{CommandDiagnostic, CommandResult, CommandStatus, cmd_diagnostic};

#[derive(Parser)]
#[command(
    name = "dodeploy",
    version,
    about = "Turn a docker-compose.yaml into deployable Terraform for AWS, GCP and Azure"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Parse a compose file and report findings + recommendations
    Analyze {
        /// path to docker-compose.yaml
        path: Option<String>,
        /// target provider (aws|gcp|azure)
        #[arg(long, value_name = "id", default_value = "aws")]
        provider: String,
        /// write structured JSON result
        #[arg(long)]
        json: bool,
    },
    /// Compose (or interview) → rules → Terraform fileset on disk
    Generate {
        /// path to docker-compose.yaml (omit to use the interview)
        path: Option<String>,
        /// target provider (aws|gcp|azure)
        #[arg(long, value_name = "id")]
        provider: Option<String>,
        /// budget priority (cheapest, balanced or production)
        #[arg(long, value_name = "level")]
        budget: Option<String>,
        /// output directory
        #[arg(
            short = 'o',
            long,
            value_name = "dir",
            default_value = "dodeploy-infra"
        )]
        out: String,
        /// project name (interview-only mode)
        #[arg(long)]
        name: Option<String>,
        /// skip the interactive interview
        #[arg(long)]
        no_interview: bool,
        /// explicitly run the interview (default unless --no-interview)
        #[arg(long, conflicts_with = "no_interview")]
        interview: bool,
        /// read a JSON IR spec from a file or - for stdin (implies non-interactive)
        #[arg(long, value_name = "file")]
        spec: Option<String>,
        /// render files and return them without writing to disk
        #[arg(long)]
        preview: bool,
        /// exit non-zero when generated output still contains deferred TODO items
        #[arg(long)]
        fail_on_deferred: bool,
        /// overwrite or remove modified or unmanaged generated files
        #[arg(long, conflicts_with = "preview")]
        force: bool,
        /// approve replacing an existing output directory with a different cloud provider
        #[arg(long)]
        allow_provider_change: bool,
        /// destination cloud region
        #[arg(long, value_name = "region")]
        region: Option<String>,
        /// preserve password mappings from an existing deployment when generating into a new directory
        #[arg(long, value_name = "dir")]
        previous_out: Option<String>,
        /// load and save persistent upgrade settings (default: <out>/.dodeploy-settings.json)
        #[arg(long, value_name = "file")]
        settings: Option<String>,
        /// exit non-zero when any manual production requirement or warning remains
        #[arg(long)]
        strict_production: bool,
        /// machine protocol (ndjson)
        #[arg(long, value_name = "name")]
        protocol: Option<String>,
        /// write structured JSON result
        #[arg(long)]
        json: bool,
    },
    /// Machine-readable provider, option, and command catalog
    Capabilities {
        /// emit structured JSON (the manifest is always JSON)
        #[arg(long)]
        json: bool,
    },
    /// Check your environment (terraform, runtime, compose file)
    Doctor {
        /// path to docker-compose.yaml
        path: Option<String>,
        /// write structured JSON result
        #[arg(long)]
        json: bool,
    },
    /// Run a synchronous MCP server over stdio (newline-delimited JSON-RPC 2.0)
    Mcp,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let cli = match Cli::try_parse_from(&args) {
        Ok(cli) => cli,
        Err(error) => {
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                print!("{error}");
                return ExitCode::SUCCESS;
            }
            let command = args.get(1).map(String::as_str);
            let protocol_mode = command == Some("generate")
                && args.iter().any(|arg| {
                    arg == "--protocol=ndjson"
                        || args
                            .windows(2)
                            .any(|pair| pair[0] == "--protocol" && pair[1] == "ndjson")
                });
            let json_mode = matches!(
                command,
                Some("analyze" | "generate" | "doctor" | "capabilities")
            ) && args.iter().any(|arg| arg == "--json");
            if protocol_mode || json_mode {
                let message = clap_usage_message(&error);
                let result =
                    CommandResult::new(command.unwrap_or("generate"), CommandStatus::Error)
                        .with_diagnostics(vec![cmd_diagnostic("cli", message, "cli.usage_error")]);
                if protocol_mode {
                    write_result_event(&result);
                } else {
                    println!("{}", result.to_json());
                }
            } else {
                eprint!("{error}");
            }
            return ExitCode::from(1);
        }
    };

    match cli.command {
        None => {
            println!("docker compose → terraform, for AWS · GCP · Azure");
            print!("{}", Cli::command().render_help());
            ExitCode::SUCCESS
        }
        Some(Commands::Analyze {
            path,
            provider,
            json,
        }) => run_analyze(&path, &provider, json),
        Some(Commands::Generate {
            path,
            provider,
            budget,
            out,
            name,
            no_interview,
            interview,
            spec,
            preview,
            protocol,
            fail_on_deferred,
            force,
            allow_provider_change,
            region,
            previous_out,
            settings,
            strict_production,
            json,
        }) => run_generate(
            path.as_deref(),
            provider.as_deref(),
            budget.as_deref(),
            &out,
            name.as_deref(),
            !no_interview || interview,
            spec.as_deref(),
            preview,
            protocol.as_deref(),
            fail_on_deferred,
            dodeploy::generate::GenerationControls {
                force,
                strict_production,
                allow_provider_change,
                region,
                previous_out,
                settings,
            },
            json,
        ),
        Some(Commands::Capabilities { json: _ }) => {
            println!("{}", capabilities::manifest_json());
            ExitCode::SUCCESS
        }
        Some(Commands::Doctor { path, json }) => run_doctor_cli(path.as_deref(), json),
        Some(Commands::Mcp) => {
            mcp::serve();
            ExitCode::SUCCESS
        }
    }
}

fn clap_usage_message(error: &clap::Error) -> String {
    if error.kind() == ErrorKind::InvalidValue {
        let empty_value = matches!(
            error.get(ContextKind::InvalidValue),
            Some(ContextValue::String(value)) if value.is_empty()
        );
        if empty_value && let Some(ContextValue::String(arg)) = error.get(ContextKind::InvalidArg) {
            return format!("error: option '{arg}' argument missing");
        }
    }
    error
        .to_string()
        .lines()
        .next()
        .unwrap_or("usage error")
        .to_string()
}

fn print_diagnostics(diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        let severity = match diagnostic.severity {
            dodeploy::ir::DiagnosticSeverity::Info => "info",
            dodeploy::ir::DiagnosticSeverity::Warning => "warning",
            dodeploy::ir::DiagnosticSeverity::Error => "error",
        };
        println!("  [{severity}] {}", diagnostic.message);
    }
}

fn mapped(diagnostics: &[Diagnostic]) -> Vec<CommandDiagnostic> {
    diagnostics
        .iter()
        .map(CommandDiagnostic::from_diagnostic)
        .collect()
}

fn run_analyze(path: &Option<String>, provider_raw: &str, json: bool) -> ExitCode {
    let Some(provider) = ProviderId::parse(provider_raw) else {
        let message = format!("unknown provider: {provider_raw} (expected aws|gcp|azure)");
        return emit_early_error(
            "analyze",
            None,
            "input",
            message,
            "provider.unknown",
            json,
            false,
        );
    };

    let Some(path) = path.as_deref() else {
        let message = "analyze: pass a compose file path (or use `dodeploy generate` without one)";
        return emit_early_error(
            "analyze",
            None,
            "input",
            message.to_string(),
            "input.required",
            json,
            false,
        );
    };

    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(_) => {
            let message = format!("cannot read compose file: {path}");
            return emit_early_error(
                "analyze",
                Some(provider),
                "compose",
                message,
                "input.unreadable",
                json,
                false,
            );
        }
    };

    let normalized = match compose::normalize_source_at(std::path::Path::new(path), &content) {
        Ok(normalized) => normalized,
        Err(diagnostics) => {
            if json {
                let result = CommandResult::new("analyze", CommandStatus::Error)
                    .with_provider(Some(provider))
                    .with_diagnostics(mapped(&diagnostics));
                println!("{}", result.to_json());
            } else {
                print_diagnostics(&diagnostics);
            }
            return ExitCode::from(1);
        }
    };

    let recommendations = providers::recommendations(provider, &normalized.ir);
    if json {
        let mut result = CommandResult::new("analyze", CommandStatus::Success)
            .with_provider(Some(provider))
            .with_diagnostics(mapped(&normalized.diagnostics));
        result.recommendations = recommendations;
        println!("{}", result.to_json());
        return ExitCode::SUCCESS;
    }

    println!(
        "\n=== dodeploy analyze: {path} (provider: {}) ===",
        provider.as_str()
    );
    if !normalized.diagnostics.is_empty() {
        println!("\nFindings:");
        print_diagnostics(&normalized.diagnostics);
    }
    println!(
        "\nRecommendations ({}): {}",
        provider.as_str(),
        recommendations.len()
    );
    for recommendation in &recommendations {
        let cost_tier = recommendation
            .cost_tier
            .map(cost_tier_str)
            .unwrap_or("unknown");
        println!("  [{cost_tier}] {}", recommendation.message);
        println!("      {}", recommendation.rationale);
    }
    ExitCode::SUCCESS
}

fn cost_tier_str(tier: dodeploy::ir::CostTier) -> &'static str {
    match tier {
        dodeploy::ir::CostTier::Free => "free",
        dodeploy::ir::CostTier::Low => "low",
        dodeploy::ir::CostTier::Medium => "medium",
        dodeploy::ir::CostTier::High => "high",
    }
}

fn write_result_event(result: &CommandResult) {
    println!("{}", result_event_json(result));
    let _ = std::io::stdout().flush();
}

#[allow(clippy::too_many_arguments)]
fn emit_early_error(
    command: &str,
    provider: Option<ProviderId>,
    stage: &str,
    message: String,
    code: &str,
    json: bool,
    protocol_mode: bool,
) -> ExitCode {
    if protocol_mode {
        let result = CommandResult::new(command, CommandStatus::Error)
            .with_provider(provider)
            .with_diagnostics(vec![cmd_diagnostic(stage, message, code)]);
        write_result_event(&result);
    } else if json {
        let result = CommandResult::new(command, CommandStatus::Error)
            .with_provider(provider)
            .with_diagnostics(vec![cmd_diagnostic(stage, message, code)]);
        println!("{}", result.to_json());
    } else {
        eprintln!("{message}");
    }
    ExitCode::from(1)
}

fn deferred_fails(fail_on_deferred: bool, deferred: &[String]) -> bool {
    fail_on_deferred && !deferred.is_empty()
}

#[allow(clippy::too_many_arguments)]
fn run_generate(
    path: Option<&str>,
    provider_raw: Option<&str>,
    budget_raw: Option<&str>,
    out: &str,
    name: Option<&str>,
    interview: bool,
    spec: Option<&str>,
    preview: bool,
    protocol: Option<&str>,
    fail_on_deferred: bool,
    controls: dodeploy::generate::GenerationControls,
    json: bool,
) -> ExitCode {
    let protocol_mode = protocol == Some("ndjson");
    let provider = match provider_raw {
        Some(raw) => match ProviderId::parse(raw) {
            Some(provider) => Some(provider),
            None => {
                let message = format!("unknown provider: {raw} (expected aws|gcp|azure)");
                return emit_early_error(
                    "generate",
                    None,
                    "input",
                    message,
                    "provider.unknown",
                    json,
                    protocol_mode,
                );
            }
        },
        None => None,
    };

    let budget = match budget_raw {
        Some(raw) => match Budget::parse(raw) {
            Some(budget) => Some(budget),
            None => {
                let message =
                    format!("unknown budget: {raw} (expected cheapest|balanced|production)");
                return emit_early_error(
                    "generate",
                    None,
                    "input",
                    message,
                    "budget.unknown",
                    json,
                    protocol_mode,
                );
            }
        },
        None => None,
    };

    if let Some(protocol) = protocol
        && protocol != "ndjson"
    {
        let message = format!("--protocol {protocol} is not implemented in this Rust build");
        return emit_early_error(
            "generate",
            provider,
            "input",
            message,
            "protocol.unsupported",
            json,
            false,
        );
    }

    if spec.is_some() && path.is_some() {
        let message = "cannot use a compose path together with --spec";
        return emit_early_error(
            "generate",
            provider,
            "input",
            message.to_string(),
            "input.invalid",
            json,
            protocol_mode,
        );
    }

    let interview = spec.is_none() && (interview || protocol_mode);

    if json && interview && !protocol_mode {
        let message = "--json requires --no-interview; pass --no-interview with explicit --provider/--budget/--name";
        let result = CommandResult::new("generate", CommandStatus::Error).with_diagnostics(vec![
            cmd_diagnostic("interview", message, "interview.json_unsupported"),
        ]);
        println!("{}", result.to_json());
        return ExitCode::from(1);
    }

    if interview && !protocol_mode && !std::io::stdin().is_terminal() {
        let message = "interactive interview requires a terminal (stdin is not a TTY) — re-run with --no-interview and pass --provider/--budget/--name explicitly";
        if json {
            let result =
                CommandResult::new("generate", CommandStatus::Error).with_diagnostics(vec![
                    cmd_diagnostic("interview", message, "interview.tty_required"),
                ]);
            println!("{}", result.to_json());
        } else {
            eprintln!("{message}");
        }
        return ExitCode::from(1);
    }

    let options = GenerateOptions {
        compose_path: path,
        spec_path: spec,
        provider,
        budget,
        project_name: name,
        out_dir: out,
        interview,
        preview,
    };
    let strict_production = controls.strict_production;
    let driver_outcome = if interview && protocol_mode {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        let mut driver = NdjsonDriver::new(std::io::BufReader::new(stdin.lock()), stdout);
        dodeploy::generate::generate_project_with_controls(&options, Some(&mut driver), controls)
    } else if interview {
        let mut driver = ClackDriver;
        dodeploy::generate::generate_project_with_controls(&options, Some(&mut driver), controls)
    } else {
        dodeploy::generate::generate_project_with_controls(&options, None, controls)
    };
    let outcome = match driver_outcome {
        GenerateDriverOutcome::Outcome(outcome) => outcome,
        GenerateDriverOutcome::Cancelled(message) => {
            if protocol_mode {
                let result = CommandResult::new("generate", CommandStatus::Error)
                    .with_provider(provider)
                    .with_diagnostics(vec![cmd_diagnostic(
                        "interview",
                        message,
                        "interview.cancelled",
                    )]);
                write_result_event(&result);
                return ExitCode::from(1);
            }
            let _ = cliclack::outro_cancel("Interview cancelled");
            return ExitCode::from(130);
        }
    };
    match outcome {
        GenerateOutcome::Success {
            provider: effective_provider,
            files_written,
            preview: preview_files,
            diagnostics,
            recommendations,
            deferred,
        } => {
            let fail_deferred = deferred_fails(fail_on_deferred || strict_production, &deferred);
            let check_flag = if strict_production {
                "--strict-production"
            } else {
                "--fail-on-deferred"
            };
            if protocol_mode || json {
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
                result.deferred = deferred;
                if protocol_mode {
                    write_result_event(&result);
                } else {
                    println!("{}", result.to_json());
                }
                return if fail_deferred {
                    ExitCode::from(1)
                } else {
                    ExitCode::SUCCESS
                };
            }
            if let Some(preview_files) = preview_files {
                println!("\nPreview: {} files (not written)", preview_files.len());
                for (name, content) in &preview_files {
                    println!("\n=== {name} ===");
                    print!("{content}");
                }
                println!(
                    "\n{} recommendations (see `dodeploy analyze`).",
                    recommendations.len()
                );
                if !diagnostics.is_empty() {
                    println!("\n{} note(s) from generation:", diagnostics.len());
                    print_diagnostics(&diagnostics);
                }
                if !deferred.is_empty() {
                    println!("\n{} item(s) were deferred:", deferred.len());
                    for item in &deferred {
                        println!("  • {item}");
                    }
                }
                if fail_deferred {
                    eprintln!("\nDeferred items remain ({check_flag}).");
                }
                return if fail_deferred {
                    ExitCode::from(1)
                } else {
                    ExitCode::SUCCESS
                };
            }
            println!("\nWritten {} files to {out}/", files_written.len());
            for file in &files_written {
                println!("  {file}");
            }
            println!(
                "\n{} recommendations (see `dodeploy analyze`).",
                recommendations.len()
            );
            if !diagnostics.is_empty() {
                println!("\n{} note(s) from generation:", diagnostics.len());
                print_diagnostics(&diagnostics);
            }
            if !deferred.is_empty() {
                println!("\n{} item(s) were deferred:", deferred.len());
                for item in &deferred {
                    println!("  • {item}");
                }
                println!("\nReview the TODO items before running terraform apply.");
            }
            if fail_deferred {
                eprintln!("\nDeferred items remain ({check_flag}).");
                return ExitCode::from(1);
            }
            println!("\nNext: cd {out} && terraform init && terraform plan");
            ExitCode::SUCCESS
        }
        GenerateOutcome::Error {
            provider: outcome_provider,
            diagnostics,
        } => {
            if protocol_mode || json {
                let result = CommandResult::new("generate", CommandStatus::Error)
                    .with_provider(outcome_provider.or(provider))
                    .with_diagnostics(mapped(&diagnostics));
                if protocol_mode {
                    write_result_event(&result);
                } else {
                    println!("{}", result.to_json());
                }
            } else {
                print_diagnostics(&diagnostics);
            }
            ExitCode::from(1)
        }
    }
}

fn run_doctor_cli(path: Option<&str>, json: bool) -> ExitCode {
    let checks = run_doctor(path);
    let failed = checks.iter().any(|check| check.critical && !check.ok);
    if json {
        let mut result = CommandResult::new(
            "doctor",
            if failed {
                CommandStatus::Error
            } else {
                CommandStatus::Success
            },
        );
        result.checks = Some(checks);
        println!("{}", result.to_json());
        return if failed {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
    }
    for check in &checks {
        let mark = if check.ok {
            "✓"
        } else if check.critical {
            "✗"
        } else {
            "⚠"
        };
        println!("{mark} {}: {}", check.label, check.detail);
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fail_on_deferred_only_fails_when_deferred_items_exist() {
        let none: &[String] = &[];
        let some = vec!["// TODO(dodeploy)".to_string()];
        assert!(!deferred_fails(false, &some));
        assert!(!deferred_fails(true, none));
        assert!(deferred_fails(true, &some));
    }
}
