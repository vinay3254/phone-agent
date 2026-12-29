use crate::adb::{AdbDriver, PhoneDriver};
use crate::approval::{PendingApprovals, ServerApprovalGate};
use crate::config::AgentConfig;
use crate::harness::{AgentHarness, HarnessEvent};
use crate::llm::OpenAiCompatibleClient;
use crate::store::RunStore;
use crate::ui_tree::UiTree;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::sync::{broadcast, mpsc};
use tracing::{error, info};
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    pub config: AgentConfig,
    pub events_tx: broadcast::Sender<HarnessEvent>,
    pub pending_approvals: Arc<PendingApprovals>,
}

#[derive(Debug, Deserialize)]
pub struct RunRequest {
    pub goal: String,
    pub max_steps: Option<usize>,
    pub model: Option<String>,
    pub include_screenshot: Option<bool>,
    pub save_screenshots: Option<bool>,
    pub allow_sensitive: Option<bool>,
    /// If true, runs in the background and returns `{"run_id": "..."}` immediately.
    pub async_run: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ApprovalRequest {
    pub approved: bool,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: String,
}

pub async fn serve(config: AgentConfig, host: &str, port: u16) -> anyhow::Result<()> {
    let (events_tx, _) = broadcast::channel(256);
    let state = AppState {
        config,
        events_tx,
        pending_approvals: PendingApprovals::new(),
    };
    let app = Router::new()
        .route("/health", get(health))
        .route("/devices", get(devices))
        .route("/screen", get(screen))
        .route("/run", post(run_goal))
        .route("/runs", get(list_runs))
        .route("/runs/:id", get(get_run))
        .route("/runs/:id/events", get(stream_run_events))
        .route("/runs/:id/approve", post(approve_run_action))
        .with_state(state);

    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    info!("Phone agent HTTP server listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "service": "phone-agent",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

async fn devices(State(state): State<AppState>) -> impl IntoResponse {
    let driver = AdbDriver::new(state.config.device_serial);
    match driver.list_devices().await {
        Ok(list) => (StatusCode::OK, Json(serde_json::json!({ "devices": list }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorBody {
                error: e.to_string(),
            }),
        )
            .into_response(),
    }
}

async fn screen(State(state): State<AppState>) -> impl IntoResponse {
    let driver = AdbDriver::new(state.config.device_serial);
    let focus = driver
        .current_focus()
        .await
        .unwrap_or_else(|_| "unknown".to_string());
    match driver.dump_ui().await.and_then(|xml| UiTree::parse(&xml)) {
        Ok(tree) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "focus": focus,
                "compact": tree.to_compact_prompt(80),
                "node_count": tree.nodes.len()
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(ErrorBody {
                error: e.to_string(),
            }),
        )
            .into_response(),
    }
}

async fn run_goal(
    State(state): State<AppState>,
    Json(req): Json<RunRequest>,
) -> impl IntoResponse {
    let mut cfg = state.config.clone();
    if let Some(m) = req.max_steps {
        cfg.max_steps = m;
    }
    if let Some(model) = req.model {
        cfg.model = model;
    }
    if let Some(ss) = req.include_screenshot {
        cfg.include_screenshot = ss;
    }
    if let Some(save) = req.save_screenshots {
        cfg.save_screenshots = save;
    }
    if let Some(allow) = req.allow_sensitive {
        cfg.allow_sensitive = allow;
    }

    let run_id = Uuid::new_v4().to_string();
    let driver = Arc::new(AdbDriver::new(cfg.device_serial.clone()));
    let llm = Arc::new(OpenAiCompatibleClient::from_config(&cfg));
    let gate = Arc::new(ServerApprovalGate::new(state.pending_approvals.clone(), 120));
    let harness = AgentHarness::new(driver, llm, cfg)
        .with_approval_gate(gate)
        .with_event_bus(state.events_tx.clone());

    if req.async_run.unwrap_or(false) {
        let id_clone = run_id.clone();
        let goal = req.goal.clone();
        tokio::spawn(async move {
            if let Err(e) = harness.run_with_id(id_clone.clone(), &goal).await {
                error!(run_id = %id_clone, error = %e, "Async run failed");
            }
        });
        return (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "run_id": run_id,
                "events_url": format!("/runs/{run_id}/events"),
                "approve_url": format!("/runs/{run_id}/approve")
            })),
        )
            .into_response();
    }

    match harness.run_with_id(run_id, &req.goal).await {
        Ok(report) => (StatusCode::OK, Json(report)).into_response(),
        Err(e) => {
            let status = match e {
                crate::error::AgentError::NoDevice => StatusCode::SERVICE_UNAVAILABLE,
                crate::error::AgentError::SafetyBlocked(_) => StatusCode::FORBIDDEN,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                Json(ErrorBody {
                    error: e.to_string(),
                }),
            )
                .into_response()
        }
    }
}

async fn list_runs(State(state): State<AppState>) -> impl IntoResponse {
    let store = RunStore::new(&state.config.trace_dir);
    match store.list_runs() {
        Ok(runs) => (StatusCode::OK, Json(serde_json::json!({ "runs": runs }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorBody {
                error: e.to_string(),
            }),
        )
            .into_response(),
    }
}

async fn get_run(State(state): State<AppState>, Path(id): Path<String>) -> impl IntoResponse {
    let store = RunStore::new(&state.config.trace_dir);
    match store.load_report(&id) {
        Ok(report) => (StatusCode::OK, Json(report)).into_response(),
        Err(_) => (
            StatusCode::NOT_FOUND,
            Json(ErrorBody {
                error: format!("Run '{id}' not found"),
            }),
        )
            .into_response(),
    }
}

async fn approve_run_action(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ApprovalRequest>,
) -> impl IntoResponse {
    let resolved = state.pending_approvals.resolve(&id, req.approved).await;
    if resolved {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "run_id": id, "approved": req.approved })),
        )
            .into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(ErrorBody {
                error: format!("No pending approval found for run '{id}'"),
            }),
        )
            .into_response()
    }
}

async fn stream_run_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut rx = state.events_tx.subscribe();
    let (tx, mpsc_rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            let matches = match &ev {
                HarnessEvent::RunStarted { run_id: r, .. }
                | HarnessEvent::StepObserving { run_id: r, .. }
                | HarnessEvent::StepDecision { run_id: r, .. }
                | HarnessEvent::ApprovalRequired { run_id: r, .. }
                | HarnessEvent::StepExecuted { run_id: r, .. }
                | HarnessEvent::RunFinished { run_id: r, .. } => r == &id,
            };
            if matches {
                if let Ok(json) = serde_json::to_string(&ev) {
                    if tx.send(Ok(Event::default().data(json))).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    Sse::new(MpscStream(mpsc_rx)).keep_alive(KeepAlive::default())
}

struct MpscStream<T>(mpsc::Receiver<T>);

impl<T> Stream for MpscStream<T> {
    type Item = T;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}
