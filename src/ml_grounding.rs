use crate::ui_tree::{UiNode, UiTree};
use std::collections::{HashMap, VecDeque};

/// Lightweight in-process ML/NLP UI grounding ranker.
/// Combines character trigram cosine similarity, word-token overlap,
/// and UI interactiveness priors to match natural-language queries to UI nodes.
pub struct NodeRanker;

impl NodeRanker {
    pub fn rank<'a>(tree: &'a UiTree, query: &str, top_k: usize) -> Vec<(&'a UiNode, f64)> {
        let query_norm = query.trim().to_lowercase();
        if query_norm.is_empty() {
            return Vec::new();
        }
        let q_vec = ngram_vector(&query_norm);
        let q_tokens: Vec<&str> = query_norm.split_whitespace().collect();

        let mut scored: Vec<(&UiNode, f64)> = tree
            .interactive_nodes()
            .into_iter()
            .filter_map(|node| {
                let candidate_text = format!(
                    "{} {} {}",
                    node.text,
                    node.content_desc,
                    node.resource_id.rsplit('/').next().unwrap_or("")
                )
                .trim()
                .to_lowercase();

                if candidate_text.is_empty() {
                    return None;
                }

                let c_vec = ngram_vector(&candidate_text);
                let cos = cosine_sim(&q_vec, &c_vec);

                let exact_bonus = if candidate_text == query_norm {
                    0.5
                } else if candidate_text.contains(&query_norm) {
                    0.25
                } else {
                    0.0
                };

                let token_hits = q_tokens
                    .iter()
                    .filter(|t| candidate_text.contains(**t))
                    .count() as f64
                    / q_tokens.len().max(1) as f64;

                let interactive_prior = if node.clickable || node.editable {
                    0.1
                } else {
                    0.0
                };

                let score = 0.55 * cos + 0.30 * token_hits + exact_bonus + interactive_prior;
                if score > 0.12 {
                    Some((node, score))
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(top_k);
        scored
    }

    pub fn best_match<'a>(tree: &'a UiTree, query: &str) -> Option<(&'a UiNode, f64)> {
        Self::rank(tree, query, 1).into_iter().next()
    }
}

fn ngram_vector(text: &str) -> HashMap<String, f64> {
    let padded = format!(" {text} ");
    let chars: Vec<char> = padded.chars().collect();
    let mut counts: HashMap<String, f64> = HashMap::new();
    if chars.len() < 3 {
        counts.insert(text.to_string(), 1.0);
        return counts;
    }
    for win in chars.windows(3) {
        let gram: String = win.iter().collect();
        *counts.entry(gram).or_insert(0.0) += 1.0;
    }
    counts
}

fn cosine_sim(a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> f64 {
    let mut dot = 0.0;
    for (k, va) in a {
        if let Some(vb) = b.get(k) {
            dot += va * vb;
        }
    }
    let norm_a: f64 = a.values().map(|v| v * v).sum::<f64>().sqrt();
    let norm_b: f64 = b.values().map(|v| v * v).sum::<f64>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        0.0
    } else {
        dot / (norm_a * norm_b)
    }
}

/// Detects repeated screen states or repeated identical actions so the agent
/// can recover instead of spinning in a loop.
#[derive(Debug, Default)]
pub struct LoopDetector {
    recent_fingerprints: VecDeque<u64>,
    recent_actions: VecDeque<String>,
    window: usize,
}

impl LoopDetector {
    pub fn new(window: usize) -> Self {
        Self {
            recent_fingerprints: VecDeque::with_capacity(window + 1),
            recent_actions: VecDeque::with_capacity(window + 1),
            window: window.max(2),
        }
    }

    pub fn record(&mut self, fingerprint: u64, action_sig: String) -> Option<String> {
        self.recent_fingerprints.push_back(fingerprint);
        if self.recent_fingerprints.len() > self.window {
            self.recent_fingerprints.pop_front();
        }

        self.recent_actions.push_back(action_sig);
        if self.recent_actions.len() > self.window {
            self.recent_actions.pop_front();
        }

        if self.recent_fingerprints.len() >= 3 {
            let last = *self.recent_fingerprints.back()?;
            let same_screen_count = self
                .recent_fingerprints
                .iter()
                .filter(|&&fp| fp == last)
                .count();
            if same_screen_count >= 3 {
                return Some(
                    "Screen UI has not changed for 3 consecutive steps. Try scrolling, pressing BACK, or choosing a different UI element."
                        .to_string(),
                );
            }
        }

        if self.recent_actions.len() >= 3 {
            let last_act = self.recent_actions.back()?;
            let same_act_count = self
                .recent_actions
                .iter()
                .filter(|a| *a == last_act)
                .count();
            if same_act_count >= 3 {
                return Some(
                    "You repeated the exact same action 3 times. Try an alternative path."
                        .to_string(),
                );
            }
        }

        None
    }
}
