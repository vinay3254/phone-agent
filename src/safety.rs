use crate::actions::AgentAction;
use crate::config::AgentConfig;
use crate::error::{AgentError, Result};
use crate::ui_tree::UiTree;

const SENSITIVE_KEYWORDS: &[&str] = &[
    "pay now",
    "confirm payment",
    "place order",
    "checkout",
    "purchase",
    "buy now",
    "send money",
    "transfer",
    "uninstall",
    "factory reset",
    "erase all data",
    "delete account",
];

pub struct SafetyPolicy;

impl SafetyPolicy {
    pub fn check(
        action: &AgentAction,
        tree: &UiTree,
        screen_size: Option<(i32, i32)>,
        config: &AgentConfig,
    ) -> Result<()> {
        if let AgentAction::LaunchApp { package } = action {
            if config
                .blocked_packages
                .iter()
                .any(|b| b.eq_ignore_ascii_case(package))
            {
                return Err(AgentError::SafetyBlocked(format!(
                    "Package '{package}' is in blocked_packages"
                )));
            }
        }

        if let (AgentAction::Tap { x, y }, Some((w, h))) = (action, screen_size) {
            if *x < 0 || *y < 0 || *x > w || *y > h {
                return Err(AgentError::InvalidAction(format!(
                    "Tap ({x}, {y}) is outside screen bounds ({w}x{h})"
                )));
            }
        }

        if config.strict_safety && !config.allow_sensitive {
            match action {
                AgentAction::TapNode { node_id } => {
                    if let Some(node) = tree.get(*node_id) {
                        let label = format!("{} {}", node.text, node.content_desc).to_lowercase();
                        if let Some(kw) = SENSITIVE_KEYWORDS.iter().find(|kw| label.contains(**kw))
                        {
                            return Err(AgentError::SafetyBlocked(format!(
                                "Tapping node [{node_id}] ('{}') matched sensitive keyword '{kw}'. Re-run with --allow-sensitive to permit.",
                                node.label()
                            )));
                        }
                    }
                }
                AgentAction::TapQuery { query } => {
                    let q = query.to_lowercase();
                    if let Some(kw) = SENSITIVE_KEYWORDS.iter().find(|kw| q.contains(**kw)) {
                        return Err(AgentError::SafetyBlocked(format!(
                            "TapQuery '{query}' matched sensitive keyword '{kw}'. Re-run with --allow-sensitive to permit."
                        )));
                    }
                }
                _ => {}
            }
        }

        Ok(())
    }
}
