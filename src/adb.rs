use crate::error::{AgentError, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
}

#[async_trait]
pub trait PhoneDriver: Send + Sync {
    async fn list_devices(&self) -> Result<Vec<DeviceInfo>>;
    async fn screen_size(&self) -> Result<(i32, i32)>;
    async fn dump_ui(&self) -> Result<String>;
    async fn screencap_png(&self) -> Result<Vec<u8>>;
    async fn tap(&self, x: i32, y: i32) -> Result<()>;
    async fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32) -> Result<()>;
    async fn input_text(&self, text: &str) -> Result<()>;
    async fn keyevent(&self, key: &str) -> Result<()>;
    async fn launch_app(&self, package: &str) -> Result<()>;
    async fn open_url(&self, url: &str) -> Result<()>;
    async fn list_packages(&self) -> Result<Vec<String>>;
    async fn current_focus(&self) -> Result<String>;
}

#[derive(Debug, Clone)]
pub struct AdbDriver {
    pub serial: Option<String>,
}

impl AdbDriver {
    pub fn new(serial: Option<String>) -> Self {
        Self { serial }
    }

    async fn run_adb(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut cmd = Command::new("adb");
        if let Some(ref serial) = self.serial {
            cmd.arg("-s").arg(serial);
        }
        cmd.args(args);

        let output = cmd
            .output()
            .await
            .map_err(|e| AgentError::Adb(format!("Failed to execute adb: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("no devices/emulators found") || stderr.contains("device not found") {
                return Err(AgentError::NoDevice);
            }
            return Err(AgentError::Adb(format!(
                "adb {:?} failed ({}): {}",
                args,
                output.status,
                stderr.trim()
            )));
        }
        Ok(output.stdout)
    }

    async fn run_adb_text(&self, args: &[&str]) -> Result<String> {
        let bytes = self.run_adb(args).await?;
        Ok(String::from_utf8_lossy(&bytes).to_string())
    }
}

#[async_trait]
impl PhoneDriver for AdbDriver {
    async fn list_devices(&self) -> Result<Vec<DeviceInfo>> {
        let output = Command::new("adb")
            .args(["devices", "-l"])
            .output()
            .await
            .map_err(|e| AgentError::Adb(format!("Failed to execute adb: {e}")))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut devices = Vec::new();
        for line in text.lines().skip(1) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            if let (Some(serial), Some(state)) = (parts.next(), parts.next()) {
                let model = parts
                    .find(|p| p.starts_with("model:"))
                    .map(|p| p.trim_start_matches("model:").to_string());
                devices.push(DeviceInfo {
                    serial: serial.to_string(),
                    state: state.to_string(),
                    model,
                });
            }
        }
        Ok(devices)
    }

    async fn screen_size(&self) -> Result<(i32, i32)> {
        let out = self.run_adb_text(&["shell", "wm", "size"]).await?;
        // Example: "Physical size: 1080x2400"
        for line in out.lines().rev() {
            if let Some((_, dims)) = line.split_once(':') {
                if let Some((w, h)) = dims.trim().split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.trim().parse::<i32>(), h.trim().parse::<i32>()) {
                        return Ok((w, h));
                    }
                }
            }
        }
        Err(AgentError::Adb(format!(
            "Could not parse screen size from: {out}"
        )))
    }

    async fn dump_ui(&self) -> Result<String> {
        // Dump to device temp file then cat it out for reliability across Android versions
        self.run_adb_text(&["shell", "uiautomator", "dump", "/sdcard/window_dump.xml"])
            .await?;
        self.run_adb_text(&["shell", "cat", "/sdcard/window_dump.xml"])
            .await
    }

    async fn screencap_png(&self) -> Result<Vec<u8>> {
        self.run_adb(&["exec-out", "screencap", "-p"]).await
    }

    async fn tap(&self, x: i32, y: i32) -> Result<()> {
        let xs = x.to_string();
        let ys = y.to_string();
        self.run_adb_text(&["shell", "input", "tap", &xs, &ys])
            .await?;
        Ok(())
    }

    async fn swipe(&self, x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u32) -> Result<()> {
        let args = [
            "shell",
            "input",
            "swipe",
            &x1.to_string(),
            &y1.to_string(),
            &x2.to_string(),
            &y2.to_string(),
            &duration_ms.to_string(),
        ];
        self.run_adb_text(&args).await?;
        Ok(())
    }

    async fn input_text(&self, text: &str) -> Result<()> {
        // ADB `input text` treats %s as space and requires escaping shell metacharacters
        let escaped = escape_adb_text(text);
        self.run_adb_text(&["shell", "input", "text", &escaped])
            .await?;
        Ok(())
    }

    async fn keyevent(&self, key: &str) -> Result<()> {
        let keycode = normalize_keyevent(key);
        self.run_adb_text(&["shell", "input", "keyevent", &keycode])
            .await?;
        Ok(())
    }

    async fn launch_app(&self, package: &str) -> Result<()> {
        self.run_adb_text(&[
            "shell",
            "monkey",
            "-p",
            package,
            "-c",
            "android.intent.category.LAUNCHER",
            "1",
        ])
        .await?;
        Ok(())
    }

    async fn open_url(&self, url: &str) -> Result<()> {
        self.run_adb_text(&[
            "shell",
            "am",
            "start",
            "-a",
            "android.intent.action.VIEW",
            "-d",
            url,
        ])
        .await?;
        Ok(())
    }

    async fn list_packages(&self) -> Result<Vec<String>> {
        let out = self.run_adb_text(&["shell", "pm", "list", "packages"]).await?;
        let mut pkgs: Vec<String> = out
            .lines()
            .filter_map(|l| l.trim().strip_prefix("package:").map(str::to_string))
            .collect();
        pkgs.sort();
        Ok(pkgs)
    }

    async fn current_focus(&self) -> Result<String> {
        let out = self
            .run_adb_text(&["shell", "dumpsys", "window", "windows"])
            .await?;
        for line in out.lines() {
            if line.contains("mCurrentFocus") || line.contains("mFocusedApp") {
                return Ok(line.trim().to_string());
            }
        }
        Ok("unknown".to_string())
    }
}

pub fn escape_adb_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        match ch {
            ' ' => out.push_str("%s"),
            '&' | '|' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '\\' | '"' | '\'' | '*'
            | '?' | '~' | '#' | '%' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub fn normalize_keyevent(key: &str) -> String {
    match key.trim().to_uppercase().as_str() {
        "HOME" => "KEYCODE_HOME".to_string(),
        "BACK" => "KEYCODE_BACK".to_string(),
        "ENTER" | "RETURN" => "KEYCODE_ENTER".to_string(),
        "DEL" | "BACKSPACE" => "KEYCODE_DEL".to_string(),
        "TAB" => "KEYCODE_TAB".to_string(),
        "POWER" => "KEYCODE_POWER".to_string(),
        "VOLUME_UP" => "KEYCODE_VOLUME_UP".to_string(),
        "VOLUME_DOWN" => "KEYCODE_VOLUME_DOWN".to_string(),
        "APP_SWITCH" | "RECENTS" => "KEYCODE_APP_SWITCH".to_string(),
        other => other.to_string(),
    }
}
