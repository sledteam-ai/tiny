//! Deliver a committed receipt without blocking the IRC or control tasks.
use crate::{
    control::Identity,
    sledserv::hike::{self, CuePosition},
    ui::UI,
};
use libtiny_common::MsgSource;
use serde::Serialize;
use serde_json::Value;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

const TIMEOUT: Duration = Duration::from_secs(35);
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Context {
    identity: Identity,
    config_root: PathBuf,
    program: PathBuf,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    pub request_id: String,
    pub command: &'static str,
    pub entity_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub established_current: Option<bool>,
    pub position: Option<CuePosition>,
}

impl Context {
    pub(crate) fn from_env(identity: Identity) -> Self {
        Self {
            identity,
            config_root: std::env::var_os("SLEDTEAM_CONFIG_ROOT")
                .unwrap_or_default()
                .into(),
            program: std::env::var_os("SLEDTEAM_HANDLEBAR_EXECUTABLE")
                .unwrap_or_default()
                .into(),
        }
    }

    pub(crate) fn invoke(&self, ui: &UI, origin: &MsgSource, receipt: Receipt) {
        let context = self.clone();
        let ui = ui.clone();
        let origin = origin.clone();
        tokio::task::spawn_local(async move {
            let result = context.deliver(&ui, &receipt).await;
            let line = match result {
                Ok(message) => message,
                Err(error) => {
                    format!("Terrain committed. Presentation update not applied: {error}")
                }
            };
            hike::report(&ui, &origin, &[line]);
            ui.draw();
        });
    }

    async fn deliver(&self, ui: &UI, receipt: &Receipt) -> Result<String, String> {
        if !self.config_root.is_absolute() || !self.program.is_absolute() {
            log::warn!("Handlebar presentation executor unresolved");
            return Err("installed Handlebar invocation paths are unavailable".into());
        }
        let request = serde_json::json!({
            "schema_version": 1, "config_root": self.config_root,
            "identity": self.identity, "receipt": receipt,
        });
        let mut child = Command::new(&self.program)
            .args(["presentation-update", &request.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .inspect_err(|error| {
                log::warn!(
                    "Handlebar presentation spawn failed kind={:?}",
                    error.kind()
                )
            })
            .map_err(|error| format!("start Handlebar: {error}"))?;
        let mut stdout = child
            .stdout
            .take()
            .expect("piped stdout")
            .take(MAX_RESPONSE + 1);
        let mut output = Vec::new();
        let deadline = ui.deadline(tokio::time::Instant::now() + TIMEOUT);
        let result = tokio::select! {
            result = async {
                stdout.read_to_end(&mut output).await?;
                if output.len() as u64 > MAX_RESPONSE {
                    log::warn!("Handlebar presentation reply oversized");
                    return Err(std::io::Error::other("Handlebar response exceeds limit"));
                }
                child.wait().await
            } => result.map_err(|error| {
                log::warn!("Handlebar presentation stream or wait failed kind={:?}", error.kind());
                error.to_string()
            }),
            elapsed = deadline => Err(if elapsed {
                log::warn!("Handlebar presentation deadline exceeded");
                "Handlebar invocation timed out".into()
            } else {
                "Tiny is closing".into()
            }),
        };
        let status = match result {
            Ok(status) => status,
            Err(error) => {
                // Kill and reap on both expiration and orderly Tiny shutdown.
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(error);
            }
        };
        let response: Value = serde_json::from_slice(&output).map_err(|_| {
            log::warn!("Handlebar presentation reply malformed status={status}");
            format!("invalid Handlebar response ({status})")
        })?;
        if response["schema_version"] != 1 {
            log::warn!("Handlebar presentation schema unsupported status={status}");
            return Err("unsupported Handlebar response schema".into());
        }
        if status.success()
            && response["status"] == "ok"
            && response["data"]["request_id"] == receipt.request_id
            && response["data"]["identity"] == request["identity"]
            && response["data"]["outcome"] == receipt.outcome
        {
            let data = &response["data"];
            let outcome = data["presentation"].as_str();
            let message = data["presentation_detail"]["message"].as_str();
            match (outcome, message) {
                (Some("applied" | "no_change"), Some(message)) => Ok(message.to_owned()),
                (
                    Some("deferred" | "refused" | "partial" | "unconfirmed" | "unavailable"),
                    Some(message),
                ) => Ok(format!("Terrain committed. {message}")),
                (Some("deferred"), None) => {
                    Ok("Terrain committed. Presentation transition is deferred.".into())
                }
                _ => {
                    log::warn!("Handlebar presentation outcome invalid status={status}");
                    Err("unknown Handlebar presentation outcome".into())
                }
            }
        } else {
            let code = response["error"]["code"].as_str().unwrap_or("unknown");
            let cause = if status.success() {
                "uncorrelated_reply"
            } else {
                match code {
                    "busy"
                    | "terrain_unavailable"
                    | "stale_trip"
                    | "stale_surface"
                    | "invalid_request"
                    | "no_active_trip"
                    | "installation_mismatch"
                    | "state_failure" => code,
                    _ => "unknown_exit",
                }
            };
            log::warn!("Handlebar presentation update failed status={status} cause={cause}");
            Err(match code {
                "busy" => "presentation is busy",
                "terrain_unavailable" => "current Terrain is unavailable",
                "stale_trip" | "stale_surface" => "the managed presentation has changed",
                _ => "presentation is unavailable",
            }
            .into())
        }
    }
}
