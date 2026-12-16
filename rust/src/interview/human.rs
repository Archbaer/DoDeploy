use std::io::ErrorKind;

use super::driver::{InterviewDriver, InterviewError};
use super::question::{DefaultValue, Question};

/// Human-facing driver backed by cliclack (mirrors the TS ClackDriver prompts).
pub struct ClackDriver;

pub(super) fn map_error(error: std::io::Error) -> InterviewError {
    match error.kind() {
        ErrorKind::Interrupted => InterviewError::Cancelled("Interview cancelled".to_string()),
        ErrorKind::NotConnected => InterviewError::Failed(format!(
            "interactive interview requires a terminal ({error}) — re-run with --no-interview or a protocol"
        )),
        _ => InterviewError::Failed(format!("interview prompt failed: {error}")),
    }
}

fn explain(question: &Question) {
    eprintln!("  why: {}", question.why);
    for detail in &question.details {
        eprintln!("  note: {detail}");
    }
}

impl InterviewDriver for ClackDriver {
    fn ask_text(&mut self, question: &Question) -> Result<String, InterviewError> {
        explain(question);
        let mut input = cliclack::input(question.prompt.as_str()).required(false);
        if let Some(DefaultValue::Text(default)) = &question.default {
            input = input.default_input(default);
        }
        input.interact::<String>().map_err(map_error)
    }

    fn ask_select(&mut self, question: &Question) -> Result<String, InterviewError> {
        explain(question);
        let mut select = cliclack::select::<String>(question.prompt.as_str());
        for option in &question.options {
            select = select.item(
                option.value.clone(),
                option.label.clone(),
                option.hint.clone().unwrap_or_default(),
            );
        }
        if let Some(DefaultValue::Text(default)) = &question.default {
            select = select.initial_value(default.clone());
        }
        select.interact().map_err(map_error)
    }

    fn ask_confirm(&mut self, question: &Question) -> Result<bool, InterviewError> {
        explain(question);
        let initial = match &question.default {
            Some(DefaultValue::Bool(value)) => *value,
            _ => true,
        };
        let default_label = if initial { "yes" } else { "no" };
        loop {
            let mut input = cliclack::input(question.prompt.as_str())
                .required(false)
                .default_input(default_label);
            let raw = input.interact::<String>().map_err(map_error)?;
            match raw.trim().to_ascii_lowercase().as_str() {
                "" => return Ok(initial),
                "y" | "yes" | "true" | "1" => return Ok(true),
                "n" | "no" | "false" | "0" => return Ok(false),
                _ => {
                    eprintln!("  note: answer yes or no (or press Enter for {default_label})");
                }
            }
        }
    }
}
