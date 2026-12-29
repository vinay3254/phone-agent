use clap::Parser;
use phone_agent::adb::{AdbDriver, PhoneDriver};
use phone_agent::approval::{AutoDenyGate, CliPromptGate};
use phone_agent::cli::{Cli, Commands};
use phone_agent::config::AgentConfig;
use phone_agent::harness::AgentHarness;
use phone_agent::llm::OpenAiCompatibleClient;
use phone_agent::ml_grounding::NodeRanker;
use phone_agent::server;
use phone_agent::store::RunStore;
use phone_agent::ui_tree::UiTree;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    let mut config = AgentConfig {
        api_base: cli.api_base.clone(),
        api_key: cli.api_key.clone(),
        model: cli.model.clone(),
        device_serial: cli.serial.clone(),
        trace_dir: cli.trace_dir.clone(),
        ..AgentConfig::default()
    };

    match cli.command {
        Commands::Doctor => {
            let driver = AdbDriver::new(config.device_serial.clone());
            println!("== Phone Agent Doctor ==");
            match driver.list_devices().await {
                Ok(devs) if devs.is_empty() => {
                    println!("[WARN] ADB is working, but no Android devices are connected.");
                    println!("       Connect a phone with USB debugging enabled and run `adb devices`.");
                }
                Ok(devs) => {
                    println!("[OK]   Connected devices: {}", devs.len());
                    for d in devs {
                        println!(
                            "       - {} ({}) model={}",
                            d.serial,
                            d.state,
                            d.model.as_deref().unwrap_or("unknown")
                        );
                    }
                }
                Err(e) => println!("[ERR]  ADB check failed: {e}"),
            }

            let probe_url = format!("{}/models", config.api_base.trim_end_matches('/'));
            let client = reqwest::Client::new();
            let mut req = client.get(&probe_url);
            if let Some(ref key) = config.api_key {
                req = req.bearer_auth(key);
            }
            match req.send().await {
                Ok(resp) => println!(
                    "[OK]   LLM endpoint {} responded with {}",
                    probe_url,
                    resp.status()
                ),
                Err(e) => println!(
                    "[WARN] Could not reach LLM endpoint {} ({e}). Start Ollama or set PHONE_AGENT_API_BASE.",
                    probe_url
                ),
            }
        }
        Commands::Devices => {
            let driver = AdbDriver::new(config.device_serial.clone());
            let devs = driver.list_devices().await?;
            println!("{}", serde_json::to_string_pretty(&devs)?);
        }
        Commands::Inspect { max_nodes } => {
            let driver = AdbDriver::new(config.device_serial.clone());
            let focus = driver.current_focus().await.unwrap_or_default();
            let xml = driver.dump_ui().await?;
            let tree = UiTree::parse(&xml)?;
            println!("Focus: {focus}");
            println!("{}", tree.to_compact_prompt(max_nodes));
        }
        Commands::Match { query, top_k } => {
            let driver = AdbDriver::new(config.device_serial.clone());
            let xml = driver.dump_ui().await?;
            let tree = UiTree::parse(&xml)?;
            let matches = NodeRanker::rank(&tree, &query, top_k);
            if matches.is_empty() {
                println!("No matching UI nodes found for '{query}'.");
            } else {
                for (node, score) in matches {
                    let (cx, cy) = node.bounds.center();
                    println!(
                        "score={score:.3}  [{}] {} '{}' @({cx},{cy})",
                        node.id,
                        node.short_class(),
                        node.label()
                    );
                }
            }
        }
        Commands::Run {
            goal,
            max_steps,
            vision,
            save_screenshots,
            interactive,
            allow_sensitive,
        } => {
            config.max_steps = max_steps;
            config.include_screenshot = vision;
            config.save_screenshots = save_screenshots;
            config.allow_sensitive = allow_sensitive;

            let driver = Arc::new(AdbDriver::new(config.device_serial.clone()));
            let llm = Arc::new(OpenAiCompatibleClient::from_config(&config));
            let gate: Arc<dyn phone_agent::approval::ApprovalGate> = if interactive {
                Arc::new(CliPromptGate)
            } else {
                Arc::new(AutoDenyGate)
            };
            let harness = AgentHarness::new(driver, llm, config).with_approval_gate(gate);

            let report = harness.run(&goal).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Commands::Runs => {
            let store = RunStore::new(&config.trace_dir);
            let runs = store.list_runs()?;
            println!("{}", serde_json::to_string_pretty(&runs)?);
        }
        Commands::Trace { run_id } => {
            let store = RunStore::new(&config.trace_dir);
            let report = store.load_report(&run_id)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Commands::Serve { host, port } => {
            server::serve(config, &host, port).await?;
        }
    }

    Ok(())
}
