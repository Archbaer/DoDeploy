use super::*;

pub(super) const FETCH_SCRIPT: &str = r#"if ! command -v aws >/dev/null 2>&1; then
  dnf install -y awscli-2 || exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  dnf install -y python3 || exit 1
fi
dodeploy_fetch_secret() {
  local dd_arn="$1" dd_dest="$2" dd_try
  for dd_try in 1 2 3 4 5 6; do
    if aws secretsmanager get-secret-value --region '${var.region}' --secret-id "$dd_arn" --output json > "$dd_dest.response" 2>/dev/null; then
      if python3 -c '
import json, sys
with open(sys.argv[1], encoding="utf-8") as source:
    value = json.load(source).get("SecretString")
if not isinstance(value, str):
    sys.exit(1)
with open(sys.argv[2], "w", encoding="utf-8", newline="") as target:
    target.write(value)
' "$dd_dest.response" "$dd_dest" 2>/dev/null; then
        rm -f "$dd_dest.response"
        return 0
      fi
    fi
    rm -f "$dd_dest.response"
    if [ "$dd_try" -lt 6 ]; then
      sleep 10
    fi
  done
  echo "Failed to retrieve a secret from AWS Secrets Manager" >&2
  return 1
}
dodeploy_run_secrets() {
  python3 -c '
import os, subprocess, sys
count = int(sys.argv[1])
for index in range(count):
    key = sys.argv[2 + index * 2]
    with open(sys.argv[3 + index * 2], encoding="utf-8", newline="") as source:
        value = source.read()
    if chr(0) in value:
        sys.exit("Secret cannot be passed as an environment variable")
    os.environ[key] = value
sys.exit(subprocess.call(sys.argv[2 + count * 2:]))
' "$@"
}
"#;

fn shell_literal(value: &str) -> String {
    shell_quote(&escape_template_markers(value))
}

pub(super) fn ec2_secrets(ir: &ProjectIR) -> Vec<SecretSpec> {
    let units = ec2_unit_indices(ir);
    secret_specs(ir)
        .into_iter()
        .filter(|spec| units.contains(&spec.unit_idx))
        .collect()
}

/// Wrap one container launch so its secrets are isolated from other containers.
pub(super) fn wrap_run(
    ir: &ProjectIR,
    unit_idx: usize,
    specs: &[SecretSpec],
    mut env_parts: Vec<String>,
) -> (Vec<String>, Option<Launch>) {
    let unit = &ir.compute[unit_idx];
    let own: Vec<&SecretSpec> = specs
        .iter()
        .filter(|spec| spec.unit_idx == unit_idx)
        .collect();
    if own.is_empty() {
        return (env_parts, None);
    }
    let mut before = String::from(
        "(\numask 077\ndodeploy_tmp=$(mktemp -d) || exit 1\ntrap 'rm -rf \"$dodeploy_tmp\"' EXIT\n",
    );
    let mut environment = Vec::new();
    let mut persistent = Vec::new();
    let directory = format!("/var/lib/dodeploy-secrets/{}", tf_name(&unit.name));
    for (index, spec) in own.iter().enumerate() {
        before.push_str(&format!(
            "dodeploy_fetch_secret '${{aws_secretsmanager_secret.{}.arn}}' \"$dodeploy_tmp/{index}\" || exit 1\n",
            spec.label
        ));
        if let Some(path) = crate::providers::runtime::ec2_secret_file(unit, &spec.key) {
            let host = format!("{directory}/{}", spec.label);
            persistent.push(format!(
                "install -m 0444 \"$dodeploy_tmp/{index}\" {} || exit 1\n",
                shell_literal(&host)
            ));
            env_parts.push(format!(
                "-e {}",
                shell_literal(&format!("{}={path}", spec.key))
            ));
            env_parts.push(format!(
                "-v {}",
                shell_literal(&format!("{host}:{path}:ro"))
            ));
        } else {
            env_parts.push(format!("-e {}", shell_literal(&spec.env_name)));
            environment.push(format!(
                "{} \"$dodeploy_tmp/{index}\"",
                shell_literal(&spec.env_name)
            ));
        }
    }
    if !persistent.is_empty() {
        before.push_str(&format!(
            "install -d -m 0700 /var/lib/dodeploy-secrets {} || exit 1\n",
            shell_literal(&directory)
        ));
        for line in persistent {
            before.push_str(&line);
        }
    }
    let prefix = if environment.is_empty() {
        String::new()
    } else {
        format!(
            "dodeploy_run_secrets {} {} ",
            environment.len(),
            environment.join(" ")
        )
    };
    (env_parts, Some(Launch { before, prefix }))
}

pub(super) struct Launch {
    before: String,
    prefix: String,
}

impl Launch {
    pub(super) fn finish(self, command: &str) -> String {
        format!(
            "{}{}{command} || exit 1\n) || exit 1",
            self.before, self.prefix
        )
    }
}

pub(super) fn iam_section(ir: &ProjectIR, specs: &[SecretSpec], has_ecr_role: bool) -> String {
    if specs.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let role = if has_ecr_role {
        "ec2_ecr"
    } else {
        out.push_str(&format!(
            r#"resource "aws_iam_role" "ec2_secrets" {{
  name = {}
  assume_role_policy = jsonencode({{
    Version = "2012-10-17"
    Statement = [{{
      Effect    = "Allow"
      Principal = {{ Service = "ec2.amazonaws.com" }}
      Action    = "sts:AssumeRole"
    }}]
  }})
}}

resource "aws_iam_instance_profile" "ec2_secrets" {{
  name = {}
  role = aws_iam_role.ec2_secrets.name
}}

"#,
            scoped_name(ir, "ec2-secrets", 64),
            scoped_name(ir, "ec2-secrets", 128)
        ));
        "ec2_secrets"
    };
    let resources = specs
        .iter()
        .map(|spec| format!("          aws_secretsmanager_secret.{}.arn", spec.label))
        .collect::<Vec<_>>()
        .join(",\n");
    out.push_str(&format!(
        r#"resource "aws_iam_role_policy" "ec2_secrets" {{
  name = {}
  role = aws_iam_role.{role}.name
  policy = jsonencode({{
    Version = "2012-10-17"
    Statement = [{{
      Effect   = "Allow"
      Action   = ["secretsmanager:GetSecretValue"]
      Resource = [
{resources}
      ]
    }}]
  }})
}}

"#,
        scoped_name(ir, "ec2-secrets", 128)
    ));
    out
}
