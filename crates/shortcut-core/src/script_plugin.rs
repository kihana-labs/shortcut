use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use shortcut_sdk::{
    CommandSpec, Effect, Plugin, PluginContext, PluginError, PluginMetadata, PluginRequest,
    PluginResponse, PluginResult, Preview, ScriptPluginManifest, View,
};

const DEFAULT_SCRIPT_TIMEOUT: Duration = Duration::from_secs(5);

/// Adapter that runs a curated out-of-process plugin over `shortcut-sdk`'s JSON stdio protocol.
///
/// Each invocation writes a single `PluginRequest` JSON object to stdin and parses a single
/// `PluginResponse` JSON object from stdout, enforcing a strict wall-clock timeout so a
/// stalled script can never freeze the launcher.
pub struct ScriptPlugin {
    plugin_dir: PathBuf,
    manifest: ScriptPluginManifest,
    timeout: Duration,
}

impl ScriptPlugin {
    pub fn from_dir(plugin_dir: impl AsRef<Path>) -> Result<Self, String> {
        Self::from_dir_with_timeout(plugin_dir, DEFAULT_SCRIPT_TIMEOUT)
    }

    pub fn from_dir_with_timeout(
        plugin_dir: impl AsRef<Path>,
        timeout: Duration,
    ) -> Result<Self, String> {
        let plugin_dir = plugin_dir.as_ref().to_path_buf();
        let manifest_path = plugin_dir.join("plugin.json");
        let raw = std::fs::read_to_string(&manifest_path)
            .map_err(|err| format!("failed to read {}: {err}", manifest_path.display()))?;
        let manifest: ScriptPluginManifest = serde_json::from_str(&raw)
            .map_err(|err| format!("invalid {}: {err}", manifest_path.display()))?;

        Ok(Self {
            plugin_dir,
            manifest,
            timeout,
        })
    }

    fn call(&self, request: &PluginRequest) -> PluginResult<PluginResponse> {
        let mut child = Command::new(&self.manifest.command)
            .args(&self.manifest.args)
            .current_dir(&self.plugin_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| {
                PluginError::Runtime(format!(
                    "failed to spawn `{}` for plugin `{}`: {err}",
                    self.manifest.command, self.manifest.id
                ))
            })?;

        let payload = serde_json::to_vec(request)
            .map_err(|err| PluginError::Runtime(format!("serialize request failed: {err}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(&payload)
                .map_err(|err| PluginError::Runtime(format!("write stdin failed: {err}")))?;
        }

        // Drain stdout and stderr concurrently to avoid pipe deadlocks on large outputs.
        let stdout_handle = child.stdout.take().map(|mut out| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = out.read_to_end(&mut buf);
                buf
            })
        });
        let stderr_handle = child.stderr.take().map(|mut err| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = err.read_to_end(&mut buf);
                buf
            })
        });

        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if start.elapsed() >= self.timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(PluginError::Runtime(format!(
                            "plugin `{}` timed out after {}ms",
                            self.manifest.id,
                            self.timeout.as_millis()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(PluginError::Runtime(format!("wait failed: {err}")));
                }
            }
        };

        let stdout = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        if !status.success() {
            let err_text = String::from_utf8_lossy(&stderr).trim().to_string();
            return Err(PluginError::Runtime(format!(
                "plugin `{}` exited with {}: {}",
                self.manifest.id,
                status,
                if err_text.is_empty() {
                    "no stderr".to_string()
                } else {
                    err_text
                }
            )));
        }

        let response: PluginResponse = serde_json::from_slice(&stdout).map_err(|err| {
            let raw = String::from_utf8_lossy(&stdout);
            PluginError::Runtime(format!(
                "invalid JSON from plugin `{}`: {err} (stdout: {raw})",
                self.manifest.id
            ))
        })?;

        if let PluginResponse::Error { message } = response {
            return Err(PluginError::Runtime(message));
        }

        Ok(response)
    }
}

impl Plugin for ScriptPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata::from(&self.manifest)
    }

    fn commands(&self, ctx: &PluginContext) -> Vec<CommandSpec> {
        let req = PluginRequest::Commands {
            config_dir: ctx.config_dir.display().to_string(),
            plugin_data_dir: ctx.plugin_data_dir.display().to_string(),
        };
        match self.call(&req) {
            Ok(PluginResponse::Commands { commands }) => commands,
            Ok(_) | Err(_) => Vec::new(),
        }
    }

    fn preview(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> Option<Preview> {
        let req = PluginRequest::Preview {
            command_id: command_id.to_string(),
            args: args.to_vec(),
            config_dir: ctx.config_dir.display().to_string(),
            plugin_data_dir: ctx.plugin_data_dir.display().to_string(),
        };
        match self.call(&req) {
            Ok(PluginResponse::Preview { preview }) => preview,
            _ => None,
        }
    }

    fn execute(
        &self,
        command_id: &str,
        args: &[String],
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        let req = PluginRequest::Execute {
            command_id: command_id.to_string(),
            args: args.to_vec(),
            config_dir: ctx.config_dir.display().to_string(),
            plugin_data_dir: ctx.plugin_data_dir.display().to_string(),
        };
        match self.call(&req)? {
            PluginResponse::Effects { effects } => Ok(effects),
            other => Err(PluginError::Runtime(format!(
                "unexpected response to execute: {other:?}"
            ))),
        }
    }

    fn query(&self, command_id: &str, query: &str, ctx: &PluginContext) -> PluginResult<View> {
        let req = PluginRequest::Query {
            command_id: command_id.to_string(),
            query: query.to_string(),
            config_dir: ctx.config_dir.display().to_string(),
            plugin_data_dir: ctx.plugin_data_dir.display().to_string(),
        };
        match self.call(&req)? {
            PluginResponse::View { view } => Ok(view),
            other => Err(PluginError::Runtime(format!(
                "unexpected response to query: {other:?}"
            ))),
        }
    }

    fn action(
        &self,
        command_id: &str,
        action_id: &str,
        item_id: Option<&str>,
        payload: Option<&str>,
        ctx: &PluginContext,
    ) -> PluginResult<Vec<Effect>> {
        let req = PluginRequest::Action {
            command_id: command_id.to_string(),
            action_id: action_id.to_string(),
            item_id: item_id.map(str::to_string),
            payload: payload.map(str::to_string),
            config_dir: ctx.config_dir.display().to_string(),
            plugin_data_dir: ctx.plugin_data_dir.display().to_string(),
        };
        match self.call(&req)? {
            PluginResponse::Effects { effects } => Ok(effects),
            other => Err(PluginError::Runtime(format!(
                "unexpected response to action: {other:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kills_stalled_script_on_timeout() {
        let plugin = ScriptPlugin {
            plugin_dir: PathBuf::from("."),
            manifest: ScriptPluginManifest {
                id: "hang".into(),
                name: "Hang".into(),
                description: "Test timeout".into(),
                version: "0.1.0".into(),
                author: None,
                command: "python3".into(),
                args: vec!["-c".into(), "import time; time.sleep(10)".into()],
            },
            timeout: Duration::from_millis(120),
        };
        let ctx = PluginContext::new(PathBuf::from("/tmp/shortcut-test"), "hang");
        let err = plugin.execute("test", &[], &ctx).unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }
}
