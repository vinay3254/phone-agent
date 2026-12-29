use crate::actions::AgentDecision;
use crate::config::AgentConfig;
use crate::error::{AgentError, Result};
use async_trait::async_trait;
use base64::Engine;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone)]
pub struct ObservationContext {
    pub goal: String,
    pub step: usize,
    pub max_steps: usize,
    pub screen_size: (i32, i32),
    pub current_focus: String,
    pub ui_summary: String,
    pub history: Vec<String>,
    pub hint: Option<String>,
    pub screenshot_png: Option<Vec<u8>>,
}

#[async_trait]
pub trait LlmClient: Send + Sync {
    async fn decide(&self, ctx: &ObservationContext) -> Result<AgentDecision>;
}

pub struct OpenAiCompatibleClient {
    http: Client,
    api_base: String,
    api_key: Option<String>,
    model: String,
}

impl OpenAiCompatibleClient {
    pub fn from_config(config: &AgentConfig) -> Self {
        Self {
            http: Client::new(),
            api_base: config.api_base.trim_end_matches('/').to_string(),
            api_key: config.api_key.clone(),
            model: config.model.clone(),
        }
    }

    fn system_prompt() -> &'static str {
        r#"You are an Android phone automation agent. Given the user's goal, current screen UI nodes, and recent action history, choose the single best next action.

Respond ONLY with valid JSON matching this schema:
{
  "thought": "brief reasoning about what you see and why you chose this action",
  "action": { ... }
}

Supported action objects:
- {"type": "tap_node", "node_id": 4}
- {"type": "tap_query", "query": "Search"}
- {"type": "tap", "x": 540, "y": 1200}
- {"type": "swipe", "direction": "up" | "down" | "left" | "right"}
- {"type": "type_text", "text": "hello", "node_id": 5, "submit": true}
- {"type": "press_key", "key": "HOME" | "BACK" | "ENTER"}
- {"type": "launch_app", "package": "com.android.settings"}
- {"type": "open_url", "url": "https://example.com"}
- {"type": "list_apps"}
- {"type": "scroll_to_text", "query": "Battery", "max_scrolls": 4}
- {"type": "wait", "ms": 1000}
- {"type": "done", "summary": "what was accomplished"}
- {"type": "fail", "reason": "why the goal cannot be completed"}

Prefer tap_node or tap_query over raw coordinates when a UI node is listed. Call "done" as soon as the goal is satisfied."#
    }

    fn build_user_text(ctx: &ObservationContext) -> String {
        let mut s = format!(
            "Goal: {}\nStep: {}/{}\nScreen: {}x{}\nFocus: {}\n\nInteractive UI Nodes:\n{}",
            ctx.goal,
            ctx.step,
            ctx.max_steps,
            ctx.screen_size.0,
            ctx.screen_size.1,
            ctx.current_focus,
            ctx.ui_summary
        );
        if !ctx.history.is_empty() {
            s.push_str("\n\nRecent History:\n");
            for h in ctx.history.iter().rev().take(6).rev() {
                s.push_str("- ");
                s.push_str(h);
                s.push('\n');
            }
        }
        if let Some(ref hint) = ctx.hint {
            s.push_str("\n\n[Harness Hint]: ");
            s.push_str(hint);
        }
        s
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Debug, Serialize, Deserialize)]
struct ChatMessage {
    content: Option<String>,
}

#[async_trait]
impl LlmClient for OpenAiCompatibleClient {
    async fn decide(&self, ctx: &ObservationContext) -> Result<AgentDecision> {
        let url = format!("{}/chat/completions", self.api_base);
        let user_text = Self::build_user_text(ctx);

        let user_content = if let Some(ref png) = ctx.screenshot_png {
            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
            json!([
                {"type": "text", "text": user_text},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}}
            ])
        } else {
            json!(user_text)
        };

        let payload = json!({
            "model": self.model,
            "temperature": 0.1,
            "messages": [
                {"role": "system", "content": Self::system_prompt()},
                {"role": "user", "content": user_content}
            ]
        });

        let mut req = self.http.post(&url).json(&payload);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| AgentError::Llm(format!("HTTP request to {url} failed: {e}")))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| AgentError::Llm(format!("Failed reading LLM response: {e}")))?;

        if !status.is_success() {
            return Err(AgentError::Llm(format!(
                "LLM API returned {status}: {}",
                body.chars().take(400).collect::<String>()
            )));
        }

        let parsed: ChatCompletionResponse = serde_json::from_str(&body)
            .map_err(|e| AgentError::Llm(format!("Invalid chat completion JSON: {e}")))?;

        let content = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .ok_or_else(|| AgentError::Llm("LLM returned empty choices".to_string()))?;

        AgentDecision::parse_from_llm(&content)
    }
}
