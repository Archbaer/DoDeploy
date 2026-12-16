use std::fs;
use std::process::Command;

use crate::compose::normalize_source;
use crate::result::CommandCheck;

fn terraform_check() -> CommandCheck {
    probe_terraform("terraform")
}

fn probe_terraform(program: &str) -> CommandCheck {
    let output = Command::new(program).arg("version").output();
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
        Ok(output) => {
            let status = output.status;
            let summary = summarize_output(&output);
            let detail = if summary.is_empty() {
                format!("found but `{program} version` failed ({status})")
            } else {
                format!("found but `{program} version` failed ({status}): {summary}")
            };
            CommandCheck {
                id: "terraform".to_string(),
                label: "Terraform CLI".to_string(),
                ok: false,
                critical: false,
                detail,
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => CommandCheck {
            id: "terraform".to_string(),
            label: "Terraform CLI".to_string(),
            ok: false,
            critical: false,
            detail: "not found — install it to apply the generated HCL (advisory for generation)"
                .to_string(),
        },
        Err(error) => CommandCheck {
            id: "terraform".to_string(),
            label: "Terraform CLI".to_string(),
            ok: false,
            critical: false,
            detail: format!("found but could not run `{program} version`: {error}"),
        },
    }
}

fn summarize_output(output: &std::process::Output) -> String {
    let raw = if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    };
    let text = String::from_utf8_lossy(raw);
    let joined = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    const MAX_CHARS: usize = 200;
    if joined.chars().count() > MAX_CHARS {
        let mut truncated: String = joined.chars().take(MAX_CHARS).collect();
        truncated.push('…');
        truncated
    } else {
        joined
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_binary_is_reported_as_not_found() {
        let check = probe_terraform("/nonexistent/dodeploy-test-terraform");
        assert!(!check.ok);
        assert!(check.detail.contains("not found"), "{}", check.detail);
    }

    #[cfg(unix)]
    #[test]
    fn failing_binary_is_reported_as_found_but_failed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "dodeploy-doctor-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("terraform-fail");
        fs::write(
            &script,
            "#!/bin/sh\necho 'Error: something broke' >&2\nexit 2\n",
        )
        .unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        let check = probe_terraform(script.to_str().unwrap());
        let _ = fs::remove_dir_all(&dir);
        assert!(!check.ok);
        assert!(check.detail.contains("failed"), "{}", check.detail);
        assert!(check.detail.contains("exit status: 2"), "{}", check.detail);
        assert!(
            check.detail.contains("Error: something broke"),
            "{}",
            check.detail
        );
        assert!(!check.detail.contains("not found"), "{}", check.detail);
    }

    #[cfg(unix)]
    #[test]
    fn successful_binary_reports_version() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "dodeploy-doctor-ok-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("terraform-ok");
        fs::write(&script, "#!/bin/sh\necho 'Terraform v1.9.8'\n").unwrap();
        let mut permissions = fs::metadata(&script).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&script, permissions).unwrap();
        let check = probe_terraform(script.to_str().unwrap());
        let _ = fs::remove_dir_all(&dir);
        assert!(check.ok);
        assert_eq!(check.detail, "found (v1.9.8)");
    }
}
