use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// OpenAI-compatible chat completions base URL (e.g. http://localhost:11434/v1 or https://api.openai.com/v1)
    pub api_base: String,
    /// API key (optional for local Ollama/vLLM)
    pub api_key: Option<String>,
    /// Model identifier (e.g. qwen2.5-vl:7b, gpt-4o-mini, llama3.2-vision)
    pub model: String,
    /// Whether to attach base64 PNG screenshots in observations (for vision-language models)
    pub include_screenshot: bool,
    /// Whether to save per-step PNG screenshots into trace_dir/screenshots/<run_id>/
    pub save_screenshots: bool,
    /// Number of retries for transient ADB/LLM failures
    pub max_retries: usize,
    /// Optional ADB device serial
    pub device_serial: Option<String>,
    /// Maximum agent loop steps per run
    pub max_steps: usize,
    /// Delay in milliseconds after executing an action before re-observing
    pub step_delay_ms: u64,
    /// Directory to store JSONL run traces and optional screenshots
    pub trace_dir: PathBuf,
    /// Packages explicitly blocked from being launched or interacted with
    pub blocked_packages: Vec<String>,
    /// Require confirmation or block sensitive actions (payments, uninstall, factory reset, etc.)
    pub strict_safety: bool,
    /// Auto-approve sensitive actions only when explicitly enabled (default false)
    pub allow_sensitive: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            api_base: std::env::var("PHONE_AGENT_API_BASE")
                .unwrap_or_else(|_| "http://localhost:11434/v1".to_string()),
            api_key: std::env::var("PHONE_AGENT_API_KEY").ok(),
            model: std::env::var("PHONE_AGENT_MODEL")
                .unwrap_or_else(|_| "qwen2.5:7b".to_string()),
            include_screenshot: false,
            save_screenshots: false,
            max_retries: 2,
            device_serial: std::env::var("ANDROID_SERIAL").ok(),
            max_steps: 20,
            step_delay_ms: 900,
            trace_dir: PathBuf::from("./traces"),
            blocked_packages: vec![
                "com.android.vending".to_string(),
            ],
            strict_safety: true,
            allow_sensitive: false,
        }
    }
}
