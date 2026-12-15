use std::io::{BufRead, Write};

use serde::Serialize;
use serde_json::Value;

use crate::result::CommandResult;

use super::driver::{InterviewDriver, InterviewError};
use super::question::{Question, QuestionKind, TextFormat, is_valid_port};

#[derive(Serialize)]
struct QuestionEvent<'a> {
    #[serde(rename = "type")]
    event_type: &'static str,
    #[serde(flatten)]
    question: &'a Question,
}

#[derive(Serialize)]
struct ErrorEvent<'a> {
    #[serde(rename = "type")]
    event_type: &'static str,
    id: &'a str,
    code: &'a str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

pub fn question_event_json(question: &Question) -> String {
    serde_json::to_string(&QuestionEvent {
        event_type: "question",
        question,
    })
    .expect("question event serializes")
}

pub fn error_event_json(
    id: &str,
    code: &str,
    message: impl Into<String>,
    hint: Option<&str>,
) -> String {
    serde_json::to_string(&ErrorEvent {
        event_type: "error",
        id,
        code,
        message: message.into(),
        hint: hint.map(str::to_string),
    })
    .expect("error event serializes")
}

/// Wraps the existing `--json` CommandResult as the protocol's final `result` event.
pub fn result_event_json(result: &CommandResult) -> String {
    let serialized = result.to_json();
    format!("{{\"type\":\"result\",{}", &serialized[1..])
}

enum Answer {
    Text(String),
    Select(String),
    Confirm(bool),
}

fn validate_answer(question: &Question, value: &Value) -> Result<Answer, (String, String)> {
    match question.kind {
        QuestionKind::Confirm => value.as_bool().map(Answer::Confirm).ok_or_else(|| {
            (
                format!(
                    "invalid value for \"{}\": expected a boolean (true or false)",
                    question.id
                ),
                "Send true or false.".to_string(),
            )
        }),
        QuestionKind::Select => {
            let candidate = value.as_str().ok_or_else(|| {
                (
                    format!(
                        "invalid value for \"{}\": expected one of the offered option values",
                        question.id
                    ),
                    "Send the option value as a JSON string.".to_string(),
                )
            })?;
            if question.options.is_empty()
                || question
                    .options
                    .iter()
                    .any(|option| option.value == candidate)
            {
                Ok(Answer::Select(candidate.to_string()))
            } else {
                let offered = question
                    .options
                    .iter()
                    .map(|option| option.value.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                Err((
                    format!(
                        "invalid value for \"{}\": expected one of: {offered}",
                        question.id
                    ),
                    "Use one of the offered option values.".to_string(),
                ))
            }
        }
        QuestionKind::Text => {
            let text = if let Some(candidate) = value.as_str() {
                candidate.to_string()
            } else if question.format == TextFormat::Port {
                if let Some(number) = value.as_u64() {
                    number.to_string()
                } else {
                    return Err((
                        format!(
                            "invalid value for \"{}\": port must be an integer from 1 to 65535",
                            question.id
                        ),
                        "Send a string or integer between 1 and 65535.".to_string(),
                    ));
                }
            } else {
                return Err((
                    format!("invalid value for \"{}\": expected a string", question.id),
                    "Send the answer value as a JSON string.".to_string(),
                ));
            };
            if question.format == TextFormat::Port && !is_valid_port(&text) {
                return Err((
                    format!(
                        "invalid value for \"{}\": port must be an integer from 1 to 65535",
                        question.id
                    ),
                    "Send a value such as \"8080\" (no leading zeros or spaces).".to_string(),
                ));
            }
            Ok(Answer::Text(text))
        }
    }
}

/// Streaming NDJSON interview driver: one question/error line out per event and one answer line in.
pub struct NdjsonDriver<R: BufRead, W: Write> {
    reader: R,
    writer: W,
}

impl<R: BufRead, W: Write> NdjsonDriver<R, W> {
    pub fn new(reader: R, writer: W) -> Self {
        Self { reader, writer }
    }

    fn write_line(&mut self, line: &str) -> Result<(), InterviewError> {
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.write_all(b"\n"))
            .and_then(|()| self.writer.flush())
            .map_err(|error| InterviewError::Failed(format!("cannot write NDJSON event: {error}")))
    }

    fn emit_error(
        &mut self,
        id: &str,
        code: &str,
        message: impl Into<String>,
        hint: &str,
    ) -> Result<(), InterviewError> {
        let line = error_event_json(id, code, message, Some(hint));
        self.write_line(&line)
    }

    fn ask(&mut self, question: &Question) -> Result<Answer, InterviewError> {
        self.write_line(&question_event_json(question))?;
        loop {
            let mut line = String::new();
            let bytes = self.reader.read_line(&mut line).map_err(|error| {
                InterviewError::Failed(format!("cannot read NDJSON answer: {error}"))
            })?;
            if bytes == 0 {
                let message = format!(
                    "unexpected end of input while waiting for answer to \"{}\"",
                    question.id
                );
                self.emit_error(
                    &question.id,
                    "interview.eof",
                    message.clone(),
                    "Send an answer event for the current question, or use --no-interview.",
                )?;
                return Err(InterviewError::Failed(message));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed: Value = match serde_json::from_str(trimmed) {
                Ok(value) => value,
                Err(_) => {
                    self.emit_error(
                        &question.id,
                        "interview.invalid_answer",
                        "answer must be a single-line JSON object",
                        "Send one JSON object per line: {\"type\":\"answer\",\"id\":\"...\",\"value\":...}.",
                    )?;
                    self.write_line(&question_event_json(question))?;
                    continue;
                }
            };
            let Some(object) = parsed.as_object() else {
                self.emit_error(
                    &question.id,
                    "interview.invalid_answer",
                    "answer must be a JSON object",
                    "Send one JSON object per line: {\"type\":\"answer\",\"id\":\"...\",\"value\":...}.",
                )?;
                self.write_line(&question_event_json(question))?;
                continue;
            };
            if object.get("type").and_then(Value::as_str) == Some("cancel") {
                let message = "interview cancelled by client".to_string();
                self.emit_error(
                    &question.id,
                    "interview.cancelled",
                    message.clone(),
                    "Restart with --protocol ndjson to answer the interview.",
                )?;
                return Err(InterviewError::Failed(message));
            }
            if object.get("type").and_then(Value::as_str) != Some("answer") {
                self.emit_error(
                    &question.id,
                    "interview.invalid_answer",
                    "expected an event with type \"answer\"",
                    "Send {\"type\":\"answer\",\"id\":\"<id>\",\"value\":<value>}.",
                )?;
                self.write_line(&question_event_json(question))?;
                continue;
            }
            let answer_id = object.get("id").and_then(Value::as_str);
            if answer_id != Some(question.id.as_str()) {
                self.emit_error(
                    &question.id,
                    "interview.invalid_answer",
                    format!(
                        "expected an answer for id \"{}\" but got {:?}",
                        question.id, answer_id
                    ),
                    "Echo the current question id in the answer event.",
                )?;
                self.write_line(&question_event_json(question))?;
                continue;
            }
            let Some(value) = object.get("value") else {
                self.emit_error(
                    &question.id,
                    "interview.invalid_answer",
                    "answer event is missing a value",
                    "Include a \"value\" field in the answer event.",
                )?;
                self.write_line(&question_event_json(question))?;
                continue;
            };
            match validate_answer(question, value) {
                Ok(answer) => return Ok(answer),
                Err((message, hint)) => {
                    self.emit_error(&question.id, "interview.invalid_answer", message, &hint)?;
                    self.write_line(&question_event_json(question))?;
                }
            }
        }
    }
}

impl<R: BufRead, W: Write> InterviewDriver for NdjsonDriver<R, W> {
    fn ask_text(&mut self, question: &Question) -> Result<String, InterviewError> {
        match self.ask(question)? {
            Answer::Text(value) => Ok(value),
            _ => Err(InterviewError::Failed(format!(
                "protocol driver received a non-text answer for \"{}\"",
                question.id
            ))),
        }
    }

    fn ask_select(&mut self, question: &Question) -> Result<String, InterviewError> {
        match self.ask(question)? {
            Answer::Select(value) => Ok(value),
            _ => Err(InterviewError::Failed(format!(
                "protocol driver received a non-select answer for \"{}\"",
                question.id
            ))),
        }
    }

    fn ask_confirm(&mut self, question: &Question) -> Result<bool, InterviewError> {
        match self.ask(question)? {
            Answer::Confirm(value) => Ok(value),
            _ => Err(InterviewError::Failed(format!(
                "protocol driver received a non-confirm answer for \"{}\"",
                question.id
            ))),
        }
    }
}
