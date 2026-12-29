use async_trait::async_trait;
use std::io::{self, Write};
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};

#[async_trait]
pub trait ApprovalGate: Send + Sync {
    async fn request_approval(&self, run_id: &str, step: usize, reason: &str) -> bool;
}

/// Non-interactive gate: denies sensitive actions unless --allow-sensitive is set.
pub struct AutoDenyGate;

#[async_trait]
impl ApprovalGate for AutoDenyGate {
    async fn request_approval(&self, _run_id: &str, _step: usize, _reason: &str) -> bool {
        false
    }
}

/// Interactive CLI prompt gate for human-in-the-loop confirmation.
pub struct CliPromptGate;

#[async_trait]
impl ApprovalGate for CliPromptGate {
    async fn request_approval(&self, run_id: &str, step: usize, reason: &str) -> bool {
        let reason = reason.to_string();
        let run_id = run_id.to_string();
        tokio::task::spawn_blocking(move || {
            print!(
                "\n[APPROVAL REQUIRED] run={run_id} step={step}\nReason: {reason}\nAllow this action? [y/N]: "
            );
            let _ = io::stdout().flush();
            let mut input = String::new();
            if io::stdin().read_line(&mut input).is_ok() {
                matches!(input.trim().to_lowercase().as_str(), "y" | "yes")
            } else {
                false
            }
        })
        .await
        .unwrap_or(false)
    }
}

/// Server-mode async approval gate resolved via HTTP `POST /runs/:id/approve`.
#[derive(Default)]
pub struct PendingApprovals {
    waiters: Mutex<std::collections::HashMap<String, oneshot::Sender<bool>>>,
}

impl PendingApprovals {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub async fn register(&self, run_id: &str) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().await.insert(run_id.to_string(), tx);
        rx
    }

    pub async fn resolve(&self, run_id: &str, approved: bool) -> bool {
        if let Some(tx) = self.waiters.lock().await.remove(run_id) {
            tx.send(approved).is_ok()
        } else {
            false
        }
    }
}

pub struct ServerApprovalGate {
    pending: Arc<PendingApprovals>,
    timeout_secs: u64,
}

impl ServerApprovalGate {
    pub fn new(pending: Arc<PendingApprovals>, timeout_secs: u64) -> Self {
        Self {
            pending,
            timeout_secs,
        }
    }
}

#[async_trait]
impl ApprovalGate for ServerApprovalGate {
    async fn request_approval(&self, run_id: &str, _step: usize, _reason: &str) -> bool {
        let rx = self.pending.register(run_id).await;
        match tokio::time::timeout(std::time::Duration::from_secs(self.timeout_secs), rx).await {
            Ok(Ok(approved)) => approved,
            _ => false,
        }
    }
}
