use thiserror::Error;

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("ADB error: {0}")]
    Adb(String),

    #[error("No Android device connected (check `adb devices`)")]
    NoDevice,

    #[error("UI tree parse error: {0}")]
    UiParse(String),

    #[error("LLM provider error: {0}")]
    Llm(String),

    #[error("Invalid agent action: {0}")]
    InvalidAction(String),

    #[error("Safety policy blocked action: {0}")]
    SafetyBlocked(String),

    #[error("Agent reached max steps ({0}) without completing goal")]
    MaxStepsExceeded(usize),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, AgentError>;
