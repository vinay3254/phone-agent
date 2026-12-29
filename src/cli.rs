use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "phone-agent",
    version,
    about = "AI Agent Harness for Android Phone Automation over ADB"
)]
pub struct Cli {
    /// ADB device serial (overrides ANDROID_SERIAL)
    #[arg(long, global = true, env = "ANDROID_SERIAL")]
    pub serial: Option<String>,

    /// OpenAI-compatible API base URL
    #[arg(
        long,
        global = true,
        env = "PHONE_AGENT_API_BASE",
        default_value = "http://localhost:11434/v1"
    )]
    pub api_base: String,

    /// API key for LLM provider
    #[arg(long, global = true, env = "PHONE_AGENT_API_KEY")]
    pub api_key: Option<String>,

    /// Model name
    #[arg(
        long,
        global = true,
        env = "PHONE_AGENT_MODEL",
        default_value = "qwen2.5:7b"
    )]
    pub model: String,

    /// Directory for JSONL run traces
    #[arg(long, global = true, default_value = "./traces")]
    pub trace_dir: PathBuf,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Check ADB, connected devices, and LLM endpoint health
    Doctor,
    /// List connected Android devices
    Devices,
    /// Dump and display the current phone UI tree
    Inspect {
        #[arg(long, default_value_t = 60)]
        max_nodes: usize,
    },
    /// Rank UI nodes on the current screen against a natural-language query
    Match {
        query: String,
        #[arg(long, default_value_t = 5)]
        top_k: usize,
    },
    /// Run the autonomous AI agent loop to accomplish a goal
    Run {
        goal: String,
        #[arg(long, default_value_t = 20)]
        max_steps: usize,
        #[arg(long, default_value_t = false)]
        vision: bool,
        #[arg(long, default_value_t = false)]
        save_screenshots: bool,
        #[arg(short = 'i', long, default_value_t = false)]
        interactive: bool,
        #[arg(long, default_value_t = false)]
        allow_sensitive: bool,
    },
    /// List recorded agent runs
    Runs,
    /// Show detailed step trace for a recorded run
    Trace {
        run_id: String,
    },
    /// Start the HTTP backend server
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8787)]
        port: u16,
    },
}
