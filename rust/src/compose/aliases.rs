use super::*;

#[derive(Default)]
pub(super) struct Networks {
    pub names: Vec<String>,
    pub aliases: Vec<(String, String)>,
}

pub(super) fn parse(path: &[String], mapping: &Mapping, issues: &mut Vec<Issue>) -> Networks {
    let mut result = Networks::default();
    let Some(value) = mapping.get("networks") else {
        result.names.push("default".to_string());
        return result;
    };
    result.names = validate_string_list_or_map(path, "networks", value, issues);
    if result.names.is_empty() {
        result.names.push("default".to_string());
    }
    if let Value::Mapping(networks) = value {
        for (network, config) in networks {
            let Some(network) = key_to_string(network) else {
                continue;
            };
            let Some(aliases) = config.get("aliases") else {
                continue;
            };
            let alias_path = child(&child(&child(path, "networks"), &network), "aliases");
            match aliases {
                Value::Sequence(items) => {
                    for item in items {
                        match item.as_str() {
                            Some(alias)
                                if !alias.is_empty()
                                    && !alias.chars().any(|c| {
                                        c.is_whitespace()
                                            || c.is_control()
                                            || matches!(c, '/' | ':' | '@' | '?' | '#')
                                    }) =>
                            {
                                result.aliases.push((network.clone(), alias.to_string()));
                            }
                            _ => issues.push(Issue::new(
                                &alias_path,
                                "expected a nonempty network alias hostname",
                            )),
                        }
                    }
                }
                _ => issues.push(Issue::new(
                    &alias_path,
                    "Invalid input: expected array of network aliases",
                )),
            }
        }
    }
    result
}

enum Resolution {
    Unchanged,
    Service(String),
    Manual(String),
}

struct Resolver<'a> {
    services: &'a [(String, ComposeService)],
}

impl Resolver<'_> {
    fn resolve(&self, caller: &str, caller_networks: &Networks, host: &str) -> Resolution {
        let mut all: Vec<(&str, &str)> = Vec::new();
        for (name, service) in self.services {
            if !service.profiles.is_empty() {
                continue;
            }
            for (network, alias) in &service.networks.aliases {
                if alias.eq_ignore_ascii_case(host) {
                    all.push((name, network));
                }
            }
        }
        if all.is_empty() {
            return Resolution::Unchanged;
        }
        let shared: Vec<(&str, &str)> = all
            .iter()
            .copied()
            .filter(|(_, network)| caller_networks.names.iter().any(|n| n == network))
            .collect();
        let candidates = if shared.is_empty() { &all } else { &shared };
        let mut targets: IndexSet<&str> = candidates.iter().map(|(name, _)| *name).collect();

        if let Some((name, _)) = self
            .services
            .iter()
            .find(|(name, service)| service.profiles.is_empty() && name.eq_ignore_ascii_case(host))
        {
            targets.insert(name);
        }
        if targets.len() == 1 {
            let target = *targets.iter().next().unwrap();
            if target == host {
                Resolution::Unchanged
            } else {
                Resolution::Service(target.to_string())
            }
        } else {
            let names = targets
                .iter()
                .map(|name| serde_json::to_string(name).unwrap_or_default())
                .collect::<Vec<_>>()
                .join(", ");
            Resolution::Manual(format!(
                "ambiguous network alias {} matches services {names}; use the intended service name in {}",
                serde_json::to_string(host).unwrap_or_default(),
                serde_json::to_string(caller).unwrap_or_default()
            ))
        }
    }
}

fn address_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    crate::providers::connections::host_prefix(key).is_some()
        || upper == "ADDRESS"
        || upper.ends_with("_ADDRESS")
        || upper.ends_with("_ADDR")
        || upper.ends_with("_ENDPOINT")
        || upper.ends_with("_SERVER")
}

pub(super) fn resolve(compose: &mut ComposeFile, diagnostics: &mut Vec<Diagnostic>) {
    if !compose
        .services
        .iter()
        .any(|(_, service)| !service.networks.aliases.is_empty())
    {
        return;
    }
    // Collect rewritten values before mutating the services.
    let mut updates = Vec::new();
    {
        let resolver = Resolver {
            services: &compose.services,
        };
        for (index, (name, service)) in compose.services.iter().enumerate() {
            if !service.profiles.is_empty() {
                continue;
            }
            let mut rewrite = |field: &str, value: &str, address: bool| -> String {
                let mut lookup = |host: &str| -> Option<String> {
                    match resolver.resolve(name, &service.networks, host) {
                        Resolution::Unchanged => None,
                        Resolution::Service(target) => Some(target),
                        Resolution::Manual(message) => {
                            let message = format!(
                                "service {}: {field}: {message}",
                                serde_json::to_string(name).unwrap_or_default()
                            );
                            if !diagnostics.iter().any(|d| d.message == message) {
                                diagnostics.push(Diagnostic::manual_requirement(
                                    DiagnosticStage::Normalize,
                                    message,
                                ));
                            }
                            None
                        }
                    }
                };
                let mut replacements: Vec<(usize, usize, String)> = Vec::new();
                for url in crate::topology::parse_urls(value) {
                    if url.host.is_empty() {
                        continue;
                    }
                    let start = url.host.as_ptr() as usize - value.as_ptr() as usize;
                    let end = start + url.host.len();
                    if value.get(start..end) == Some(url.host)
                        && let Some(target) = lookup(url.host)
                    {
                        replacements.push((start, end, target));
                    }
                }
                if address && !value.contains("://") {
                    let trimmed = value.trim();
                    let start = value.len() - value.trim_start().len();
                    let (host, valid) = match trimmed.rsplit_once(':') {
                        Some((host, port)) => (
                            host,
                            !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()),
                        ),
                        None => (trimmed, true),
                    };
                    if valid
                        && !host.is_empty()
                        && let Some(target) = lookup(host)
                    {
                        replacements.push((start, start + host.len(), target));
                    }
                }
                let mut out = value.to_string();
                replacements.sort_by_key(|item| item.0);
                for (start, end, target) in replacements.into_iter().rev() {
                    out.replace_range(start..end, &target);
                }
                out
            };

            let env: IndexMap<String, String> = service
                .environment
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        rewrite(
                            &format!(
                                "environment {}",
                                serde_json::to_string(key).unwrap_or_default()
                            ),
                            value,
                            address_key(key),
                        ),
                    )
                })
                .collect();

            let mut argv = |field: &str, args: &Option<Argv>| -> Option<Argv> {
                args.as_ref().map(|args| match args {
                    Argv::String(text) => Argv::String(rewrite(field, text, false)),
                    Argv::Array(items) => Argv::Array(
                        items
                            .iter()
                            .map(|item| rewrite(field, item, false))
                            .collect(),
                    ),
                })
            };
            let command = argv("command", &service.command);
            let entrypoint = argv("entrypoint", &service.entrypoint);
            let health = service
                .healthcheck
                .as_ref()
                .map(|health| argv("healthcheck", &health.test));
            updates.push((index, env, command, entrypoint, health));
        }
    }
    for (index, env, command, entrypoint, health) in updates {
        let service = &mut compose.services[index].1;
        service.environment = env;
        service.command = command;
        service.entrypoint = entrypoint;
        if let (Some(check), Some(test)) = (&mut service.healthcheck, health) {
            check.test = test;
        }
    }
}
