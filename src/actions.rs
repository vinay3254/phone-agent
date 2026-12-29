use crate::error::{AgentError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SwipeDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentAction {
    Tap {
        x: i32,
        y: i32,
    },
    TapNode {
        node_id: usize,
    },
    TapQuery {
        query: String,
    },
    Swipe {
        direction: SwipeDirection,
    },
    SwipeCoords {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        #[serde(default = "default_swipe_ms")]
        duration_ms: u32,
    },
    TypeText {
        text: String,
        #[serde(default)]
        node_id: Option<usize>,
        #[serde(default)]
        submit: Option<bool>,
    },
    PressKey {
        key: String,
    },
    LaunchApp {
        package: String,
    },
    OpenUrl {
        url: String,
    },
    ListApps,
    ScrollToText {
        query: String,
        #[serde(default)]
        max_scrolls: Option<usize>,
    },
    Wait {
        #[serde(default = "default_wait_ms")]
        ms: u64,
    },
    Done {
        summary: String,
    },
    Fail {
        reason: String,
    },
}

fn default_swipe_ms() -> u32 {
    300
}

fn default_wait_ms() -> u64 {
    1000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDecision {
    pub thought: String,
    pub action: AgentAction,
}

impl AgentDecision {
    pub fn parse_from_llm(raw: &str) -> Result<Self> {
        let cleaned = strip_markdown_fences(raw);
        if let Ok(parsed) = serde_json::from_str::<AgentDecision>(cleaned) {
            return Ok(parsed);
        }

        // Fallback: try extracting the first JSON object from mixed prose
        if let (Some(start), Some(end)) = (cleaned.find('{'), cleaned.rfind('}')) {
            if start < end {
                let slice = &cleaned[start..=end];
                if let Ok(parsed) = serde_json::from_str::<AgentDecision>(slice) {
                    return Ok(parsed);
                }
            }
        }

        Err(AgentError::InvalidAction(format!(
            "Could not parse JSON AgentDecision from model output: {}",
            raw.chars().take(240).collect::<String>()
        )))
    }
}

fn strip_markdown_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```json") {
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some(inner) = rest.strip_suffix("```") {
            return inner.trim();
        }
    }
    trimmed
}
