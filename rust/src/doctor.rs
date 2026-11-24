use std::fs;
use std::process::Command;

use crate::compose::normalize_source;
use crate::result::CommandCheck;

fn terraform_check() -> CommandCheck {
    let output = Command::new("terraform").arg("version").output();
    match output {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            let version = text
                .lines()
                .find_map(|line| line.strip_prefix("Terraform v"))
                .and_then(|rest| rest.split_whitespace().next())
                .unwrap_or("unknown");
            CommandCheck {
                id: "terraform".to_string(),
                label: "Terraform CLI".to_string(),
                ok: true,
                critical: false,
                detail: format!("found (v{version})"),
            }
        }
        _ => CommandCheck {
            id: "terraform".to_string(),
            label: "Terraform CLI".to_string(),
            ok: false,
            critical: false,
            detail: "not found — install it to apply the generated HCL (advisory for generation)"
                .to_string(),
        },
    }
}

fn runtime_check() -> CommandCheck {
    CommandCheck {
        id: "runtime".to_string(),
        label: "DoDeploy runtime".to_string(),
        ok: true,
        critical: false,
        detail: format!(
            "dodeploy {} ({}/{})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    }
}

pub fn run_doctor(compose_path: Option<&str>) -> Vec<CommandCheck> {
    let mut checks = vec![terraform_check(), runtime_check()];

    if let Some(path) = compose_path {
        let compose = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(_) => {
                checks.push(CommandCheck {
                    id: "compose".to_string(),
                    label: "Compose file".to_string(),
                    ok: false,
                    critical: true,
                    detail: format!("cannot read {path}"),
                });
                return checks;
            }
        };
        match normalize_source(&compose) {
            Ok(normalized) => {
                let services = normalized.ir.compute.len() + normalized.ir.datastores.len();
                checks.push(CommandCheck {
                    id: "compose".to_string(),
                    label: "Compose file".to_string(),
                    ok: true,
                    critical: false,
                    detail: format!("{path} — {services} services, valid"),
                });
            }
            Err(diagnostics) => {
                let parse_error = diagnostics
                    .iter()
                    .find(|diagnostic| diagnostic.stage == crate::ir::DiagnosticStage::Parse)
                    .or_else(|| {
                        diagnostics.iter().find(|diagnostic| {
                            diagnostic.severity == crate::ir::DiagnosticSeverity::Error
                        })
                    });
                let message = parse_error
                    .map(|diagnostic| diagnostic.message.as_str())
                    .unwrap_or("unknown normalization error");
                checks.push(CommandCheck {
                    id: "compose".to_string(),
                    label: "Compose file".to_string(),
                    ok: false,
                    critical: true,
                    detail: format!("invalid: {message}"),
                });
            }
        }
    }
    checks
}
