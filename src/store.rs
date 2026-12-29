use crate::error::Result;
use crate::harness::RunReport;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSummary {
    pub run_id: String,
    pub goal: String,
    pub success: bool,
    pub summary: String,
    pub steps_taken: usize,
    pub created_at: DateTime<Utc>,
    pub report_file: PathBuf,
}

pub struct RunStore {
    base_dir: PathBuf,
}

impl RunStore {
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
        }
    }

    fn runs_dir(&self) -> PathBuf {
        self.base_dir.join("runs")
    }

    pub fn screenshots_dir(&self, run_id: &str) -> PathBuf {
        self.base_dir.join("screenshots").join(run_id)
    }

    pub fn save_screenshot(&self, run_id: &str, step: usize, png: &[u8]) -> Result<PathBuf> {
        let dir = self.screenshots_dir(run_id);
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("step-{step:03}.png"));
        fs::write(&path, png)?;
        Ok(path)
    }

    pub fn save_report(&self, report: &RunReport) -> Result<PathBuf> {
        let dir = self.runs_dir();
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.json", report.run_id));
        let json = serde_json::to_string_pretty(report)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        fs::write(&path, json)?;
        Ok(path)
    }

    pub fn load_report(&self, run_id: &str) -> Result<RunReport> {
        let path = self.runs_dir().join(format!("{run_id}.json"));
        let data = fs::read_to_string(&path)?;
        let report: RunReport = serde_json::from_str(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        Ok(report)
    }

    pub fn list_runs(&self) -> Result<Vec<RunSummary>> {
        let dir = self.runs_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut summaries = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(data) = fs::read_to_string(&path) {
                if let Ok(report) = serde_json::from_str::<RunReport>(&data) {
                    let created_at = report
                        .steps
                        .first()
                        .map(|s| s.timestamp)
                        .unwrap_or_else(Utc::now);
                    summaries.push(RunSummary {
                        run_id: report.run_id,
                        goal: report.goal,
                        success: report.success,
                        summary: report.summary,
                        steps_taken: report.steps_taken,
                        created_at,
                        report_file: path,
                    });
                }
            }
        }
        summaries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(summaries)
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }
}
