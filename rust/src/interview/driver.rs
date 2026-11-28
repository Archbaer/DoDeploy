use std::collections::VecDeque;
use std::fmt;

use super::question::{Question, QuestionKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterviewError {
    /// The human user cancelled (Ctrl+C/Escape); callers should exit 130.
    Cancelled(String),
    /// The driver or protocol failed; callers should report an error.
    Failed(String),
}

impl fmt::Display for InterviewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for InterviewError {}

/// Synchronous interview driver contract shared by human, scripted and NDJSON modes.
pub trait InterviewDriver {
    fn ask_text(&mut self, question: &Question) -> Result<String, InterviewError>;
    fn ask_select(&mut self, question: &Question) -> Result<String, InterviewError>;
    fn ask_confirm(&mut self, question: &Question) -> Result<bool, InterviewError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedPrompt {
    pub kind: QuestionKind,
    pub id: String,
    pub message: String,
    pub options: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptedResponse {
    String(String),
    Bool(bool),
}

impl From<&str> for ScriptedResponse {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

impl From<String> for ScriptedResponse {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<bool> for ScriptedResponse {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

/// Deterministic driver for tests: replays a scripted queue of responses.
pub struct ScriptedDriver {
    queue: VecDeque<ScriptedResponse>,
    pub prompts: Vec<RecordedPrompt>,
    pub questions: Vec<Question>,
}

impl ScriptedDriver {
    pub fn new(responses: Vec<ScriptedResponse>) -> Self {
        Self {
            queue: responses.into(),
            prompts: Vec::new(),
            questions: Vec::new(),
        }
    }

    pub fn exhausted(&self) -> bool {
        self.queue.is_empty()
    }

    fn record(&mut self, question: &Question, options: Option<Vec<String>>) {
        self.prompts.push(RecordedPrompt {
            kind: question.kind,
            id: question.id.clone(),
            message: question.prompt.clone(),
            options,
        });
        self.questions.push(question.clone());
    }

    fn next(
        &mut self,
        kind: QuestionKind,
        prompt: &str,
    ) -> Result<ScriptedResponse, InterviewError> {
        self.queue.pop_front().ok_or_else(|| {
            let kind = match kind {
                QuestionKind::Text => "text",
                QuestionKind::Select => "select",
                QuestionKind::Confirm => "confirm",
            };
            InterviewError::Failed(format!(
                "ScriptedDriver: no scripted response left for {kind} ({prompt})"
            ))
        })
    }

    fn next_string(&mut self, question: &Question) -> Result<String, InterviewError> {
        let response = self.next(question.kind, &question.prompt)?;
        match response {
            ScriptedResponse::String(value) => Ok(value),
            ScriptedResponse::Bool(_) => Err(InterviewError::Failed(format!(
                "ScriptedDriver: expected a string response for {}",
                question.prompt
            ))),
        }
    }
}

impl InterviewDriver for ScriptedDriver {
    fn ask_text(&mut self, question: &Question) -> Result<String, InterviewError> {
        self.record(question, None);
        self.next_string(question)
    }

    fn ask_select(&mut self, question: &Question) -> Result<String, InterviewError> {
        let option_values = question
            .options
            .iter()
            .map(|option| option.value.clone())
            .collect::<Vec<_>>();
        self.record(question, Some(option_values));
        let value = self.next_string(question)?;
        if !question.options.is_empty()
            && !question.options.iter().any(|option| option.value == value)
        {
            return Err(InterviewError::Failed(format!(
                "ScriptedDriver: \"{value}\" was not offered for {}",
                question.prompt
            )));
        }
        Ok(value)
    }

    fn ask_confirm(&mut self, question: &Question) -> Result<bool, InterviewError> {
        self.record(question, None);
        match self.next(question.kind, &question.prompt)? {
            ScriptedResponse::Bool(value) => Ok(value),
            ScriptedResponse::String(_) => Err(InterviewError::Failed(format!(
                "ScriptedDriver: expected a boolean response for {}",
                question.prompt
            ))),
        }
    }
}
