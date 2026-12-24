//! Tracks SledServ command origins and turns response envelopes into local transcript lines.
//! Command dispatch records pending origins here; IRC receive routing consumes only recognized
//! SledServ JSON replies, leaving ordinary private messages on Tiny's normal query-tab path.

use crate::ui::terrain_browser::{BrowserRequest, INVENTORY_COMMAND, SUBTREE_COMMAND};
use libtiny_common::MsgSource;
use serde::Deserialize;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[path = "sledserv_hike.rs"]
pub(crate) mod hike;
#[path = "sledserv_whoa.rs"]
mod whoa;

pub(crate) struct LostMutation {
    origin: MsgSource,
    message: &'static str,
}

impl PendingRequest {
    fn lost(&self) -> Option<LostMutation> {
        let message = match self.continuation {
            Continuation::Whoa => whoa::UNCONFIRMED_CONCLUSION,
            Continuation::Hike(..) => hike::UNCONFIRMED,
            _ => return None,
        };
        Some(LostMutation {
            origin: self.origin.clone(),
            message,
        })
    }
}

#[path = "sledserv_catalogue.rs"]
pub(crate) mod catalogue;

impl LostMutation {
    pub(crate) fn report(self, ui: &crate::ui::UI) {
        hike::report(ui, &self.origin, &[self.message.into()]);
    }
}

pub(crate) const NICK: &str = "SledServ";

#[derive(Clone, Default)]
pub(crate) struct PendingRequests {
    inner: Rc<RefCell<VecDeque<PendingRequest>>>,
}

struct PendingRequest {
    request_id: String,
    origin: MsgSource,
    response_command_prefix: String,
    continuation: Continuation,
}

enum Continuation {
    Browser(BrowserRequest),
    Display,
    Whoa,
    JoinChannel,
    Catalogue,
    Hike(Option<u64>),
}

pub(crate) struct LocalResponse {
    pub(crate) origin: MsgSource,
    pub(crate) lines: Vec<String>,
    pub(crate) is_feedback: bool,
    pub(crate) join_ulid: Option<String>,
    pub(crate) join_label: Option<String>,
    pub(crate) catalogue: Option<Option<Vec<libtiny_common::CommandInfo<String>>>>,
    pub(crate) hike: Option<hike::Reply>,
    pub(crate) browser: Option<(BrowserRequest, Result<Option<Value>, String>)>,
}

#[derive(Deserialize)]
struct Response {
    schema_version: u32,
    request_id: Option<String>,
    command: String,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Ok { data: Option<Value> },
    Error { error: ResponseError },
}

#[derive(Deserialize)]
struct ResponseError {
    code: String,
    message: String,
    #[serde(default)]
    usage: Vec<String>,
    position: Option<Value>,
}

impl PendingRequests {
    pub(crate) fn record(&self, origin: MsgSource, command: &str, request_id: &str) -> bool {
        let continuation =
            if command.trim_start_matches('/').split_whitespace().next() == Some("whoa") {
                Continuation::Whoa
            } else {
                Continuation::Display
            };
        self.record_with_continuation(origin, command, request_id, continuation)
    }

    pub(crate) fn record_hike(
        &self,
        origin: MsgSource,
        command: &str,
        id: &str,
        focus_revision: Option<u64>,
    ) -> bool {
        self.record_with_continuation(origin, command, id, Continuation::Hike(focus_revision))
    }

    pub(crate) fn expire_mutation(&self, id: &str) -> Option<LostMutation> {
        let mut pending = self.inner.borrow_mut();
        let index = pending.iter().position(|request| {
            request.request_id == id
                && matches!(
                    request.continuation,
                    Continuation::Whoa | Continuation::Hike(..)
                )
        })?;
        pending.remove(index)?.lost()
    }

    pub(crate) fn record_join(&self, origin: MsgSource, command: &str, request_id: &str) -> bool {
        self.record_with_continuation(origin, command, request_id, Continuation::JoinChannel)
    }

    pub(crate) fn record_browser(&self, origin: MsgSource, id: &str, request: BrowserRequest) {
        let recorded =
            self.record_with_continuation(origin, "", id, Continuation::Browser(request));
        assert!(
            recorded,
            "generated browser request ID must be unique and canonical"
        );
    }

    pub(crate) fn expire_browser(&self, id: &str) -> Option<BrowserRequest> {
        let mut pending = self.inner.borrow_mut();
        let index = pending.iter().position(|request| {
            request.request_id == id && matches!(request.continuation, Continuation::Browser(_))
        })?;
        match pending.remove(index)?.continuation {
            Continuation::Browser(browser) => Some(browser),
            _ => unreachable!(),
        }
    }

    fn record_with_continuation(
        &self,
        origin: MsgSource,
        command: &str,
        request_id: &str,
        continuation: Continuation,
    ) -> bool {
        let mut pending = self.inner.borrow_mut();
        if !valid_request_id(request_id)
            || pending.iter().any(|entry| entry.request_id == request_id)
        {
            return false;
        }
        let command_label = command.trim_start_matches('/');
        let command_name = command_label
            .split_whitespace()
            .next()
            .unwrap_or(command_label);
        let response_command_prefix = match command_name {
            _ if let Continuation::Browser(browser) = &continuation => {
                browser.response_command().to_owned()
            }
            _ if matches!(continuation, Continuation::Hike(..)) => "travel.hike".to_owned(),
            _ if matches!(continuation, Continuation::Catalogue) => catalogue::RESPONSE.to_owned(),
            "whoa" => "travel.span.whoa".to_owned(),
            "shutdown" => "runtime.shutdown".to_owned(),
            "channel" => "channel.resolve".to_owned(),
            _ => format!("travel.{command_name}"),
        };
        pending.push_back(PendingRequest {
            request_id: request_id.to_owned(),
            origin,
            response_command_prefix,
            continuation,
        });
        true
    }

    pub(crate) fn matches_echo(&self, serv: &str, msg: &str) -> bool {
        #[derive(Deserialize)]
        struct RequestEcho<'a> {
            request_id: &'a str,
        }
        serde_json::from_str::<RequestEcho<'_>>(msg).is_ok_and(|echo| {
            self.inner.borrow().iter().any(|request| {
                request.request_id == echo.request_id && request.origin.serv_name() == serv
            })
        })
    }

    pub(crate) fn consume(&self, serv: &str, sender: &str, msg: &str) -> Option<LocalResponse> {
        if !sender.eq_ignore_ascii_case(NICK) {
            return None;
        }

        // Require JSON framing and a structurally valid envelope before matching an invocation.
        if !msg.starts_with('{') || !msg.ends_with('}') {
            return None;
        }
        let response: Response = serde_json::from_str(msg).ok()?;
        if response.schema_version != 1 || response.command.is_empty() {
            return None;
        }

        let request_id = response
            .request_id
            .as_deref()
            .filter(|id| valid_request_id(id))?;
        let mut pending = self.inner.borrow_mut();
        let idx = pending.iter().position(|request| {
            request.origin.serv_name() == serv
                && request.request_id == request_id
                && (match request.continuation {
                    Continuation::Hike(..) => {
                        hike::Kind::from_response(&response.command).is_some()
                            || (response.command == "travel.hike"
                                && matches!(response.outcome, Outcome::Error { .. }))
                    }
                    Continuation::Whoa | Continuation::Catalogue | Continuation::Browser(_) => {
                        response.command == request.response_command_prefix
                    }
                    _ => {
                        response.command == request.response_command_prefix
                            || response
                                .command
                                .strip_prefix(&request.response_command_prefix)
                                .is_some_and(|suffix| suffix.starts_with('.'))
                    }
                } || (!matches!(request.continuation, Continuation::Whoa)
                    && response.command == "sledserv.command"
                    && matches!(response.outcome, Outcome::Error { .. })))
        })?;
        let request = pending.remove(idx).unwrap();
        drop(pending);

        if let Continuation::Hike(revision) = request.continuation {
            let reply = hike::interpret(response, request.origin.clone(), revision);
            return Some(LocalResponse {
                origin: request.origin,
                lines: Vec::new(),
                is_feedback: false,
                join_ulid: None,
                join_label: None,
                catalogue: None,
                hike: Some(reply),
                browser: None,
            });
        }
        if let Continuation::Browser(browser) = request.continuation {
            let result = match response.outcome {
                Outcome::Ok { data } => Ok(data),
                Outcome::Error { error } => Err(error.message),
            };
            return Some(LocalResponse {
                origin: request.origin,
                lines: Vec::new(),
                is_feedback: false,
                join_ulid: None,
                join_label: None,
                catalogue: None,
                hike: None,
                browser: Some((browser, result)),
            });
        }
        if matches!(request.continuation, Continuation::Catalogue) {
            let entries = match response.outcome {
                Outcome::Ok { data: Some(data) } => catalogue::decode(data),
                _ => None,
            };
            return Some(LocalResponse {
                origin: request.origin,
                lines: Vec::new(),
                is_feedback: false,
                join_ulid: None,
                join_label: None,
                catalogue: Some(entries),
                hike: None,
                browser: None,
            });
        }
        let is_feedback = matches!(&response.outcome, Outcome::Error { .. });
        #[derive(Deserialize)]
        struct ResolvedChannel {
            ulid: String,
            label: String,
        }
        let join_resolution = match (&request.continuation, &response.outcome) {
            (Continuation::JoinChannel, Outcome::Ok { data: Some(data) }) => {
                serde_json::from_value::<ResolvedChannel>(data.clone())
                    .ok()
                    .filter(|resolved| crate::sledteam_session::is_canonical_ulid(&resolved.ulid))
            }
            _ => None,
        };
        let join_ulid = join_resolution
            .as_ref()
            .map(|resolved| resolved.ulid.clone());
        let join_label = join_resolution.map(|resolved| resolved.label);
        let lines = match (&request.continuation, &response.outcome, &join_ulid) {
            (Continuation::JoinChannel, Outcome::Ok { .. }, Some(_)) => Vec::new(),
            (Continuation::JoinChannel, Outcome::Ok { .. }, None) => {
                vec!["SledServ returned an invalid channel resolution.".to_owned()]
            }
            (Continuation::Whoa, Outcome::Ok { data }, _) => {
                vec![whoa::feedback(&request.origin, data.as_ref()).to_owned()]
            }
            _ => format_response(response),
        };
        Some(LocalResponse {
            origin: request.origin,
            lines,
            is_feedback: is_feedback
                || (matches!(request.continuation, Continuation::JoinChannel)
                    && join_ulid.is_none()),
            join_ulid,
            join_label,
            catalogue: None,
            hike: None,
            browser: None,
        })
    }

    pub(crate) fn clear_server(&self, serv: &str, mutations_only: bool) -> Vec<LostMutation> {
        let mut abandoned = Vec::new();
        self.inner.borrow_mut().retain(|request| {
            if request.origin.serv_name() != serv {
                return true;
            }
            if let Some(lost) = request.lost() {
                abandoned.push(lost);
                return false;
            }
            mutations_only
        });
        abandoned
    }

    #[cfg(test)]
    pub(crate) fn origins(&self) -> Vec<MsgSource> {
        self.inner
            .borrow()
            .iter()
            .filter(|request| !matches!(request.continuation, Continuation::Catalogue))
            .map(|request| request.origin.clone())
            .collect()
    }
}

fn format_response(response: Response) -> Vec<String> {
    if response.command == "travel.ets" {
        return Vec::new();
    }
    match response.outcome {
        Outcome::Error { error } if !error.usage.is_empty() => error
            .usage
            .into_iter()
            .enumerate()
            .map(|(index, form)| {
                if index == 0 {
                    format!("Usage: /{form}")
                } else {
                    format!("       /{form}")
                }
            })
            .collect(),
        Outcome::Error { error } => {
            log::debug!(
                "SledServ command error: command={}, code={}",
                response.command,
                error.code
            );
            vec![error.message]
        }
        Outcome::Ok { .. } if response.command == "runtime.shutdown" => {
            vec!["Shutting down Sledteam…".to_owned()]
        }
        Outcome::Ok { data: None } => vec![format!("Sledteam {}: ok", response.command)],
        Outcome::Ok { data: Some(data) } => {
            if response.command == "travel.hint" {
                return data
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|text| text.lines().map(str::to_owned).collect())
                    .unwrap_or_else(|| vec!["SledServ returned an invalid hint.".to_owned()]);
            }
            let mut lines = vec![format!("Sledteam {}:", response.command)];
            format_value(&data, 0, &mut lines);
            lines
        }
    }
}

fn format_value(value: &Value, indent: usize, lines: &mut Vec<String>) {
    let padding = "  ".repeat(indent);
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                match value {
                    Value::Array(_) | Value::Object(_) => {
                        lines.push(format!("{padding}{key}:"));
                        format_value(value, indent + 1, lines);
                    }
                    _ => lines.push(format!("{padding}{key}: {}", scalar(value))),
                }
            }
        }
        Value::Array(values) => {
            if values.is_empty() {
                lines.push(format!("{padding}(none)"));
            }
            for value in values {
                match value {
                    Value::Array(_) | Value::Object(_) => {
                        lines.push(format!("{padding}-"));
                        format_value(value, indent + 1, lines);
                    }
                    _ => lines.push(format!("{padding}- {}", scalar(value))),
                }
            }
        }
        _ => lines.push(format!("{padding}{}", scalar(value))),
    }
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "none".to_owned(),
        Value::String(value) => value.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::Array(_) | Value::Object(_) => unreachable!(),
    }
}

pub(crate) fn is_internal_response(msg: &str) -> bool {
    serde_json::from_str::<Response>(msg).is_ok_and(|response| {
        response.schema_version == 1
            && matches!(
                response.command.as_str(),
                INVENTORY_COMMAND
                    | SUBTREE_COMMAND
                    | catalogue::RESPONSE
                    | "travel.span.whoa"
                    | "travel.hike"
                    | "travel.expedition.hike"
                    | "travel.trail.hike"
                    | "travel.span.hike"
            )
            && response.request_id.as_deref().is_some_and(valid_request_id)
    })
}

fn valid_request_id(id: &str) -> bool {
    id.parse::<ulid::Ulid>()
        .is_ok_and(|parsed| parsed.to_string().eq_ignore_ascii_case(id))
}

#[cfg(test)]
#[path = "sledserv_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sledserv_correlation_tests.rs"]
mod correlation_tests;

#[path = "sledserv_reply.rs"]
mod reply;
pub(crate) use reply::{ConnectionLifetime, apply_reply};
