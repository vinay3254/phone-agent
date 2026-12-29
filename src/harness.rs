use crate::actions::{AgentAction, AgentDecision, SwipeDirection};
use crate::adb::PhoneDriver;
use crate::approval::{ApprovalGate, AutoDenyGate};
use crate::config::AgentConfig;
use crate::error::{AgentError, Result};
use crate::llm::{LlmClient, ObservationContext};
use crate::ml_grounding::{LoopDetector, NodeRanker};
use crate::safety::SafetyPolicy;
use crate::skills::AppRegistry;
use crate::store::RunStore;
use crate::ui_tree::UiTree;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use tokio::time::{sleep, Duration};
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HarnessEvent {
    RunStarted {
        run_id: String,
        goal: String,
    },
    StepObserving {
        run_id: String,
        step: usize,
        focus: String,
        node_count: usize,
    },
    StepDecision {
        run_id: String,
        step: usize,
        thought: String,
        action: AgentAction,
    },
    ApprovalRequired {
        run_id: String,
        step: usize,
        reason: String,
    },
    StepExecuted {
        run_id: String,
        step: usize,
        outcome: String,
    },
    RunFinished {
        run_id: String,
        success: bool,
        summary: String,
        steps_taken: usize,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepTrace {
    pub step: usize,
    pub timestamp: DateTime<Utc>,
    pub focus: String,
    pub ui_fingerprint: u64,
    pub thought: String,
    pub action: AgentAction,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunReport {
    pub run_id: String,
    pub goal: String,
    pub success: bool,
    pub summary: String,
    pub steps_taken: usize,
    pub trace_file: PathBuf,
    pub steps: Vec<StepTrace>,
}

pub struct AgentHarness {
    driver: Arc<dyn PhoneDriver>,
    llm: Arc<dyn LlmClient>,
    config: AgentConfig,
    approval_gate: Arc<dyn ApprovalGate>,
    events_tx: Option<broadcast::Sender<HarnessEvent>>,
}

impl AgentHarness {
    pub fn new(
        driver: Arc<dyn PhoneDriver>,
        llm: Arc<dyn LlmClient>,
        config: AgentConfig,
    ) -> Self {
        Self {
            driver,
            llm,
            config,
            approval_gate: Arc::new(AutoDenyGate),
            events_tx: None,
        }
    }

    pub fn with_approval_gate(mut self, gate: Arc<dyn ApprovalGate>) -> Self {
        self.approval_gate = gate;
        self
    }

    pub fn with_event_bus(mut self, tx: broadcast::Sender<HarnessEvent>) -> Self {
        self.events_tx = Some(tx);
        self
    }

    fn emit(&self, event: HarnessEvent) {
        if let Some(ref tx) = self.events_tx {
            let _ = tx.send(event);
        }
    }

    pub async fn run(&self, goal: &str) -> Result<RunReport> {
        let run_id = Uuid::new_v4().to_string();
        self.run_with_id(run_id, goal).await
    }

    pub async fn run_with_id(&self, run_id: String, goal: &str) -> Result<RunReport> {
        fs::create_dir_all(&self.config.trace_dir)?;
        let trace_file = self.config.trace_dir.join(format!("run-{run_id}.jsonl"));
        let store = RunStore::new(&self.config.trace_dir);

        let screen_size = self.driver.screen_size().await.unwrap_or((1080, 2400));
        let mut history: Vec<String> = Vec::new();
        let mut steps: Vec<StepTrace> = Vec::new();
        let mut loop_detector = LoopDetector::new(6);
        let mut pending_hint: Option<String> = None;

        info!(run_id = %run_id, goal = %goal, "Starting phone agent run");
        self.emit(HarnessEvent::RunStarted {
            run_id: run_id.clone(),
            goal: goal.to_string(),
        });

        for step in 1..=self.config.max_steps {
            let xml = self.dump_ui_with_retry().await?;
            let tree = UiTree::parse(&xml)?;
            let focus = self
                .driver
                .current_focus()
                .await
                .unwrap_or_else(|_| "unknown".to_string());
            let fingerprint = tree.fingerprint();
            let ui_summary = tree.to_compact_prompt(60);

            self.emit(HarnessEvent::StepObserving {
                run_id: run_id.clone(),
                step,
                focus: focus.clone(),
                node_count: tree.nodes.len(),
            });

            let screenshot_png = if self.config.include_screenshot || self.config.save_screenshots {
                self.driver.screencap_png().await.ok()
            } else {
                None
            };

            let screenshot_path = if self.config.save_screenshots {
                screenshot_png
                    .as_deref()
                    .and_then(|png| store.save_screenshot(&run_id, step, png).ok())
            } else {
                None
            };

            let ctx = ObservationContext {
                goal: goal.to_string(),
                step,
                max_steps: self.config.max_steps,
                screen_size,
                current_focus: focus.clone(),
                ui_summary,
                history: compact_history(&history, 8),
                hint: pending_hint.take(),
                screenshot_png: if self.config.include_screenshot {
                    screenshot_png
                } else {
                    None
                },
            };

            let decision = self.decide_with_retry(&ctx).await?;
            info!(step, thought = %decision.thought, action = ?decision.action, "Agent decision");
            self.emit(HarnessEvent::StepDecision {
                run_id: run_id.clone(),
                step,
                thought: decision.thought.clone(),
                action: decision.action.clone(),
            });

            // Safety check with optional HITL approval gate
            if let Err(AgentError::SafetyBlocked(reason)) =
                SafetyPolicy::check(&decision.action, &tree, Some(screen_size), &self.config)
            {
                self.emit(HarnessEvent::ApprovalRequired {
                    run_id: run_id.clone(),
                    step,
                    reason: reason.clone(),
                });
                let approved = self
                    .approval_gate
                    .request_approval(&run_id, step, &reason)
                    .await;
                if !approved {
                    return Err(AgentError::SafetyBlocked(reason));
                }
                info!(step, "Sensitive action approved by human-in-the-loop gate");
            }

            let outcome = match &decision.action {
                AgentAction::Done { summary } => {
                    let trace = StepTrace {
                        step,
                        timestamp: Utc::now(),
                        focus,
                        ui_fingerprint: fingerprint,
                        thought: decision.thought,
                        action: decision.action.clone(),
                        outcome: format!("done: {summary}"),
                        screenshot_path,
                    };
                    append_trace(&trace_file, &trace)?;
                    steps.push(trace);
                    let report = RunReport {
                        run_id: run_id.clone(),
                        goal: goal.to_string(),
                        success: true,
                        summary: summary.clone(),
                        steps_taken: step,
                        trace_file,
                        steps,
                    };
                    let _ = store.save_report(&report);
                    self.emit(HarnessEvent::RunFinished {
                        run_id,
                        success: true,
                        summary: summary.clone(),
                        steps_taken: step,
                    });
                    return Ok(report);
                }
                AgentAction::Fail { reason } => {
                    let trace = StepTrace {
                        step,
                        timestamp: Utc::now(),
                        focus,
                        ui_fingerprint: fingerprint,
                        thought: decision.thought,
                        action: decision.action.clone(),
                        outcome: format!("failed: {reason}"),
                        screenshot_path,
                    };
                    append_trace(&trace_file, &trace)?;
                    steps.push(trace);
                    let report = RunReport {
                        run_id: run_id.clone(),
                        goal: goal.to_string(),
                        success: false,
                        summary: reason.clone(),
                        steps_taken: step,
                        trace_file,
                        steps,
                    };
                    let _ = store.save_report(&report);
                    self.emit(HarnessEvent::RunFinished {
                        run_id,
                        success: false,
                        summary: reason.clone(),
                        steps_taken: step,
                    });
                    return Ok(report);
                }
                action => self.execute_action(action, &tree, screen_size).await?,
            };

            self.emit(HarnessEvent::StepExecuted {
                run_id: run_id.clone(),
                step,
                outcome: outcome.clone(),
            });

            let action_sig = serde_json::to_string(&decision.action).unwrap_or_default();
            pending_hint = loop_detector.record(fingerprint, action_sig.clone());
            if let Some(ref h) = pending_hint {
                warn!(step, hint = %h, "Loop detector triggered");
            }

            history.push(format!("step {step}: {action_sig} -> {outcome}"));

            let trace = StepTrace {
                step,
                timestamp: Utc::now(),
                focus,
                ui_fingerprint: fingerprint,
                thought: decision.thought,
                action: decision.action,
                outcome,
                screenshot_path,
            };
            append_trace(&trace_file, &trace)?;
            steps.push(trace);

            if self.config.step_delay_ms > 0 {
                sleep(Duration::from_millis(self.config.step_delay_ms)).await;
            }
        }

        Err(AgentError::MaxStepsExceeded(self.config.max_steps))
    }

    async fn dump_ui_with_retry(&self) -> Result<String> {
        let attempts = self.config.max_retries + 1;
        let mut last_err = None;
        for attempt in 0..attempts {
            match self.driver.dump_ui().await {
                Ok(xml) if !xml.trim().is_empty() => return Ok(xml),
                Ok(_) => {
                    last_err = Some(AgentError::UiParse("Empty UI dump XML".to_string()));
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
            if attempt + 1 < attempts {
                sleep(Duration::from_millis(300 * (attempt as u64 + 1))).await;
            }
        }
        Err(last_err.unwrap_or_else(|| AgentError::UiParse("UI dump failed".to_string())))
    }

    async fn decide_with_retry(&self, ctx: &ObservationContext) -> Result<AgentDecision> {
        let attempts = self.config.max_retries + 1;
        let mut last_err = None;
        for attempt in 0..attempts {
            match self.llm.decide(ctx).await {
                Ok(dec) => return Ok(dec),
                Err(e) => {
                    warn!(attempt = attempt + 1, error = %e, "LLM decision attempt failed");
                    last_err = Some(e);
                }
            }
            if attempt + 1 < attempts {
                sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
            }
        }
        Err(last_err.unwrap_or_else(|| AgentError::Llm("LLM decision failed".to_string())))
    }

    async fn execute_action(
        &self,
        action: &AgentAction,
        tree: &UiTree,
        screen_size: (i32, i32),
    ) -> Result<String> {
        match action {
            AgentAction::Tap { x, y } => {
                self.driver.tap(*x, *y).await?;
                Ok(format!("tapped ({x}, {y})"))
            }
            AgentAction::TapNode { node_id } => {
                let node = tree.get(*node_id).ok_or_else(|| {
                    AgentError::InvalidAction(format!("UI node [{node_id}] not found"))
                })?;
                let (cx, cy) = node.bounds.center();
                self.driver.tap(cx, cy).await?;
                Ok(format!("tapped node [{node_id}] '{}' at ({cx}, {cy})", node.label()))
            }
            AgentAction::TapQuery { query } => {
                let (node, score) = NodeRanker::best_match(tree, query).ok_or_else(|| {
                    AgentError::InvalidAction(format!("No UI node matched query '{query}'"))
                })?;
                let (cx, cy) = node.bounds.center();
                self.driver.tap(cx, cy).await?;
                Ok(format!(
                    "tapped matched node [{}] '{}' (score={score:.2}) at ({cx}, {cy})",
                    node.id,
                    node.label()
                ))
            }
            AgentAction::Swipe { direction } => {
                let (w, h) = screen_size;
                let (x1, y1, x2, y2) = match direction {
                    SwipeDirection::Up => (w / 2, (h * 3) / 4, w / 2, h / 4),
                    SwipeDirection::Down => (w / 2, h / 4, w / 2, (h * 3) / 4),
                    SwipeDirection::Left => ((w * 4) / 5, h / 2, w / 5, h / 2),
                    SwipeDirection::Right => (w / 5, h / 2, (w * 4) / 5, h / 2),
                };
                self.driver.swipe(x1, y1, x2, y2, 300).await?;
                Ok(format!("swiped {direction:?} ({x1},{y1})->({x2},{y2})"))
            }
            AgentAction::SwipeCoords {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                self.driver.swipe(*x1, *y1, *x2, *y2, *duration_ms).await?;
                Ok(format!("swiped ({x1},{y1})->({x2},{y2})"))
            }
            AgentAction::TypeText {
                text,
                node_id,
                submit,
            } => {
                if let Some(id) = node_id {
                    let node = tree.get(*id).ok_or_else(|| {
                        AgentError::InvalidAction(format!("UI node [{id}] not found"))
                    })?;
                    let (cx, cy) = node.bounds.center();
                    self.driver.tap(cx, cy).await?;
                    sleep(Duration::from_millis(250)).await;
                }
                self.driver.input_text(text).await?;
                if submit.unwrap_or(false) {
                    self.driver.keyevent("ENTER").await?;
                }
                Ok(format!("typed '{text}'"))
            }
            AgentAction::PressKey { key } => {
                self.driver.keyevent(key).await?;
                Ok(format!("pressed key {key}"))
            }
            AgentAction::LaunchApp { package } => {
                let installed = self.driver.list_packages().await.unwrap_or_default();
                let resolved = AppRegistry::resolve(package, &installed);
                self.driver.launch_app(&resolved).await?;
                Ok(format!("launched {resolved}"))
            }
            AgentAction::OpenUrl { url } => {
                self.driver.open_url(url).await?;
                Ok(format!("opened url {url}"))
            }
            AgentAction::ListApps => {
                let pkgs = self.driver.list_packages().await?;
                let preview: Vec<String> = pkgs.into_iter().take(35).collect();
                Ok(format!("installed packages (sample): {}", preview.join(", ")))
            }
            AgentAction::ScrollToText { query, max_scrolls } => {
                let limit = max_scrolls.unwrap_or(4);
                let (w, h) = screen_size;
                for i in 0..=limit {
                    let xml = self.dump_ui_with_retry().await?;
                    let cur_tree = UiTree::parse(&xml)?;
                    if let Some((node, score)) = NodeRanker::best_match(&cur_tree, query) {
                        if score >= 0.45 {
                            let (cx, cy) = node.bounds.center();
                            return Ok(format!(
                                "found '{}' [{}] (score={score:.2}) at ({cx},{cy}) after {i} scrolls",
                                node.label(),
                                node.id
                            ));
                        }
                    }
                    if i < limit {
                        self.driver
                            .swipe(w / 2, (h * 3) / 4, w / 2, h / 4, 320)
                            .await?;
                        sleep(Duration::from_millis(450)).await;
                    }
                }
                Ok(format!("scrolled {limit} times; '{query}' not yet visible"))
            }
            AgentAction::Wait { ms } => {
                sleep(Duration::from_millis(*ms)).await;
                Ok(format!("waited {ms}ms"))
            }
            AgentAction::Done { .. } | AgentAction::Fail { .. } => unreachable!(),
        }
    }
}

fn compact_history(history: &[String], keep_last: usize) -> Vec<String> {
    if history.len() <= keep_last {
        return history.to_vec();
    }
    let omitted = history.len() - keep_last;
    let mut out = vec![format!("({omitted} earlier steps omitted)")];
    out.extend_from_slice(&history[omitted..]);
    out
}

fn append_trace(path: &PathBuf, trace: &StepTrace) -> Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let line = serde_json::to_string(trace)
        .map_err(|e| AgentError::Io(std::io::Error::new(std::io::ErrorKind::Other, e)))?;
    writeln!(file, "{line}")?;
    Ok(())
}
