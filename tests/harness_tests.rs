use async_trait::async_trait;
use phone_agent::actions::{AgentAction, AgentDecision};
use phone_agent::adb::{escape_adb_text, DeviceInfo, PhoneDriver};
use phone_agent::approval::{PendingApprovals, ServerApprovalGate};
use phone_agent::config::AgentConfig;
use phone_agent::error::{AgentError, Result};
use phone_agent::harness::{AgentHarness, HarnessEvent};
use phone_agent::llm::{LlmClient, ObservationContext};
use phone_agent::ml_grounding::{LoopDetector, NodeRanker};
use phone_agent::safety::SafetyPolicy;
use phone_agent::skills::AppRegistry;
use phone_agent::store::RunStore;
use phone_agent::ui_tree::UiTree;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

const SAMPLE_XML: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.android.settings" content-desc="" clickable="false" enabled="true" bounds="[0,0][1080,2400]">
    <node index="1" text="Search settings" resource-id="com.android.settings:id/search_bar" class="android.widget.EditText" package="com.android.settings" content-desc="Search settings" clickable="true" enabled="true" bounds="[48,120][1032,240]" />
    <node index="2" text="Network &amp; internet" resource-id="android:id/title" class="android.widget.TextView" package="com.android.settings" content-desc="" clickable="true" enabled="true" bounds="[48,300][1032,420]" />
    <node index="3" text="Pay now" resource-id="com.shop:id/pay_btn" class="android.widget.Button" package="com.shop" content-desc="" clickable="true" enabled="true" bounds="[100,2000][980,2150]" />
  </node>
</hierarchy>"#;

#[test]
fn parses_ui_tree_and_ranks_nodes() {
    let tree = UiTree::parse(SAMPLE_XML).expect("parse XML");
    assert_eq!(tree.nodes.len(), 4);
    let interactive = tree.interactive_nodes();
    assert_eq!(interactive.len(), 3);

    let (best, score) = NodeRanker::best_match(&tree, "network internet").expect("match");
    assert_eq!(best.text, "Network & internet");
    assert!(score > 0.4);
    assert_eq!(best.bounds.center(), (540, 360));
}

#[test]
fn parses_fenced_json_decision() {
    let raw = "```json\n{\"thought\":\"Tap network\",\"action\":{\"type\":\"tap_node\",\"node_id\":2}}\n```";
    let dec = AgentDecision::parse_from_llm(raw).expect("parse fenced json");
    assert_eq!(dec.thought, "Tap network");
    assert_eq!(dec.action, AgentAction::TapNode { node_id: 2 });
}

#[test]
fn safety_policy_blocks_sensitive_tap_and_blocked_package() {
    let tree = UiTree::parse(SAMPLE_XML).unwrap();
    let cfg = AgentConfig::default();

    let err = SafetyPolicy::check(&AgentAction::TapNode { node_id: 3 }, &tree, Some((1080, 2400)), &cfg)
        .unwrap_err();
    assert!(matches!(err, AgentError::SafetyBlocked(_)));

    let err2 = SafetyPolicy::check(
        &AgentAction::LaunchApp {
            package: "com.android.vending".to_string(),
        },
        &tree,
        Some((1080, 2400)),
        &cfg,
    )
    .unwrap_err();
    assert!(matches!(err2, AgentError::SafetyBlocked(_)));
}

#[test]
fn loop_detector_triggers_on_repeated_screen() {
    let mut ld = LoopDetector::new(5);
    assert!(ld.record(42, "tap_1".into()).is_none());
    assert!(ld.record(42, "tap_2".into()).is_none());
    let hint = ld.record(42, "tap_3".into());
    assert!(hint.is_some());
}

#[test]
fn escapes_adb_shell_text() {
    assert_eq!(escape_adb_text("hello world!"), "hello%sworld!");
    assert_eq!(escape_adb_text("a&b;c"), "a\\&b\\;c");
}

#[test]
fn resolves_app_aliases_and_packages() {
    let installed = vec![
        "com.android.settings".to_string(),
        "com.spotify.music".to_string(),
    ];
    assert_eq!(AppRegistry::resolve("settings", &installed), "com.android.settings");
    assert_eq!(AppRegistry::resolve("spotify", &installed), "com.spotify.music");
    assert_eq!(AppRegistry::resolve("com.custom.app", &installed), "com.custom.app");
}

struct MockPhoneDriver {
    events: Mutex<Vec<String>>,
    fail_first_dump: AtomicUsize,
}

impl MockPhoneDriver {
    fn new(fail_dumps: usize) -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            fail_first_dump: AtomicUsize::new(fail_dumps),
        }
    }
}

#[async_trait]
impl PhoneDriver for MockPhoneDriver {
    async fn list_devices(&self) -> Result<Vec<DeviceInfo>> {
        Ok(vec![DeviceInfo {
            serial: "MOCK-001".to_string(),
            state: "device".to_string(),
            model: Some("Pixel_Mock".to_string()),
        }])
    }
    async fn screen_size(&self) -> Result<(i32, i32)> {
        Ok((1080, 2400))
    }
    async fn dump_ui(&self) -> Result<String> {
        let prev = self.fail_first_dump.load(Ordering::SeqCst);
        if prev > 0 {
            self.fail_first_dump.store(prev - 1, Ordering::SeqCst);
            return Err(AgentError::UiParse("transient empty dump".into()));
        }
        Ok(SAMPLE_XML.to_string())
    }
    async fn screencap_png(&self) -> Result<Vec<u8>> {
        Ok(vec![137, 80, 78, 71])
    }
    async fn tap(&self, x: i32, y: i32) -> Result<()> {
        self.events.lock().unwrap().push(format!("tap:{x},{y}"));
        Ok(())
    }
    async fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, _d: u32) -> Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(format!("swipe:{x1},{y1}->{x2},{y2}"));
        Ok(())
    }
    async fn input_text(&self, text: &str) -> Result<()> {
        self.events.lock().unwrap().push(format!("text:{text}"));
        Ok(())
    }
    async fn keyevent(&self, key: &str) -> Result<()> {
        self.events.lock().unwrap().push(format!("key:{key}"));
        Ok(())
    }
    async fn launch_app(&self, package: &str) -> Result<()> {
        self.events.lock().unwrap().push(format!("launch:{package}"));
        Ok(())
    }
    async fn open_url(&self, url: &str) -> Result<()> {
        self.events.lock().unwrap().push(format!("url:{url}"));
        Ok(())
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        Ok(vec![
            "com.android.settings".to_string(),
            "com.android.chrome".to_string(),
        ])
    }
    async fn current_focus(&self) -> Result<String> {
        Ok("com.android.settings/.Settings".to_string())
    }
}

struct MockLlmClient {
    decisions: Mutex<VecDeque<AgentDecision>>,
}

#[async_trait]
impl LlmClient for MockLlmClient {
    async fn decide(&self, _ctx: &ObservationContext) -> Result<AgentDecision> {
        self.decisions
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| AgentError::Llm("no more mock decisions".into()))
    }
}

#[tokio::test]
async fn harness_executes_multi_step_goal_persists_store_and_streams_events() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = AgentConfig::default();
    cfg.step_delay_ms = 0;
    cfg.save_screenshots = true;
    cfg.trace_dir = tmp.path().to_path_buf();

    let driver = Arc::new(MockPhoneDriver::new(1)); // Tests transient dump_ui retry
    let llm = Arc::new(MockLlmClient {
        decisions: Mutex::new(VecDeque::from([
            AgentDecision {
                thought: "Launch settings by alias".into(),
                action: AgentAction::LaunchApp {
                    package: "settings".into(),
                },
            },
            AgentDecision {
                thought: "Search for Wi-Fi".into(),
                action: AgentAction::TypeText {
                    text: "wifi".into(),
                    node_id: Some(1),
                    submit: Some(true),
                },
            },
            AgentDecision {
                thought: "Open Network & internet".into(),
                action: AgentAction::TapQuery {
                    query: "Network internet".into(),
                },
            },
            AgentDecision {
                thought: "Goal reached".into(),
                action: AgentAction::Done {
                    summary: "Opened Network & internet settings".into(),
                },
            },
        ])),
    });

    let (tx, mut rx) = broadcast::channel(32);
    let harness = AgentHarness::new(driver.clone(), llm, cfg.clone()).with_event_bus(tx);
    let report = harness.run("Open Wi-Fi settings").await.expect("run ok");

    assert!(report.success);
    assert_eq!(report.steps_taken, 4);
    assert!(report.trace_file.exists());
    assert!(report.steps[0].screenshot_path.as_ref().unwrap().exists());

    // Verify persistent RunStore
    let store = RunStore::new(&cfg.trace_dir);
    let runs = store.list_runs().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, report.run_id);
    let loaded = store.load_report(&report.run_id).unwrap();
    assert_eq!(loaded.steps_taken, 4);

    // Verify streamed events
    let mut saw_started = false;
    let mut saw_finished = false;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            HarnessEvent::RunStarted { .. } => saw_started = true,
            HarnessEvent::RunFinished { success, .. } => {
                saw_finished = success;
            }
            _ => {}
        }
    }
    assert!(saw_started && saw_finished);

    let recorded = driver.events.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec![
            "launch:com.android.settings",
            "tap:540,180",
            "text:wifi",
            "key:ENTER",
            "tap:540,360",
        ]
    );
}

#[tokio::test]
async fn hitl_approval_gate_allows_sensitive_action_when_approved() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = AgentConfig::default();
    cfg.step_delay_ms = 0;
    cfg.trace_dir = tmp.path().to_path_buf();

    let pending = PendingApprovals::new();
    let gate = Arc::new(ServerApprovalGate::new(pending.clone(), 5));

    let driver = Arc::new(MockPhoneDriver::new(0));
    let llm = Arc::new(MockLlmClient {
        decisions: Mutex::new(VecDeque::from([
            AgentDecision {
                thought: "Need to tap Pay now".into(),
                action: AgentAction::TapNode { node_id: 3 },
            },
            AgentDecision {
                thought: "Payment tapped".into(),
                action: AgentAction::Done {
                    summary: "Approved sensitive tap".into(),
                },
            },
        ])),
    });

    let (tx, mut rx) = broadcast::channel(32);
    let harness = AgentHarness::new(driver.clone(), llm, cfg)
        .with_approval_gate(gate)
        .with_event_bus(tx);

    let run_id = "hitl-test-run".to_string();
    let pending_clone = pending.clone();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let HarnessEvent::ApprovalRequired { run_id, .. } = ev {
                pending_clone.resolve(&run_id, true).await;
                break;
            }
        }
    });

    let report = harness
        .run_with_id(run_id, "Complete checkout")
        .await
        .expect("approved run succeeds");
    assert!(report.success);
    assert_eq!(
        driver.events.lock().unwrap().as_slice(),
        &["tap:540,2075"]
    );
}
