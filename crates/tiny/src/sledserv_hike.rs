//! Report committed Terrain receipts and dispatch their presentation continuation.

use std::{cell::RefCell, rc::Rc, time::Duration};

use libtiny_common::{MsgSource, MsgTarget};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Outcome, Response};
use crate::{
    conn::Client,
    joins::{AccessOutcome, access_canonical},
    sledteam_session::is_canonical_ulid,
    ui::{SledservReply, UI},
};

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const ACCESS_TIMEOUT: Duration = Duration::from_secs(10);
const UNCONFIRMED: &str =
    "Establishment could not be confirmed. Inspect Terrain and sled position through /ets.";

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Expedition,
    Trail,
    Span,
}

impl Kind {
    pub(super) fn from_response(command: &str) -> Option<Self> {
        match command {
            "travel.expedition.hike" => Some(Self::Expedition),
            "travel.trail.hike" => Some(Self::Trail),
            "travel.span.hike" => Some(Self::Span),
            _ => None,
        }
    }

    pub(super) fn response_command(self) -> &'static str {
        match self {
            Self::Expedition => "travel.expedition.hike",
            Self::Trail => "travel.trail.hike",
            Self::Span => "travel.span.hike",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Expedition => "Expedition",
            Self::Trail => "Trail",
            Self::Span => "Span",
        }
    }
}

#[derive(Deserialize)]
struct Entity {
    kind: Kind,
    ulid: String,
    name: String,
    parent_id: Option<String>,
    effects: Option<Effects>,
    established_current: Option<bool>,
}

#[derive(Serialize)]
pub(crate) struct CuePosition {
    expedition_id: String,
    trail_id: String,
}

#[derive(Deserialize)]
struct Position {
    expedition_id: String,
    trail_id: String,
    effects: Option<Effects>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Effects {
    Degraded { stage: String, detail: String },
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Membership {
    Join {
        channel_ulid: String,
        label: Option<String>,
    },
}

pub(crate) struct Join {
    origin: MsgSource,
    focus_revision: Option<u64>,
    entity: Entity,
}

pub(crate) struct Reply {
    pub(super) lines: Vec<String>,
    pub(super) join: Option<Join>,
    cue: Option<crate::presentation_cue::Receipt>,
    invalid_access: bool,
}

pub(super) fn interpret(
    response: Response,
    origin: MsgSource,
    focus_revision: Option<u64>,
) -> Reply {
    let mut lines = Vec::new();
    let mut join = None;
    let mut cue = None;
    let mut invalid_access = false;
    let request_id = response.request_id.clone();
    let expected = Kind::from_response(&response.command);
    match response.outcome {
        Outcome::Error { ref error } => {
            show_position(error.position.as_ref(), &mut lines);
            lines.extend(super::format_response(response));
        }
        Outcome::Ok { data } => {
            let position_field = data.as_ref().and_then(|data| data.get("position"));
            let position = show_position(position_field, &mut lines);
            let entity = field::<Entity>(data.as_ref(), "entity").filter(|entity| {
                Some(entity.kind) == expected
                    && is_canonical_ulid(&entity.ulid)
                    && match entity.kind {
                        Kind::Expedition => entity.parent_id.is_none(),
                        _ => entity.parent_id.as_ref().is_some_and(|parent| {
                            is_canonical_ulid(parent) && parent != &entity.ulid
                        }),
                    }
                    && (entity.kind == Kind::Trail || entity.established_current.is_none())
                    && !entity.name.trim().is_empty()
                    && !entity.name.contains(['\r', '\n', '\0'])
            });
            if let Some(entity) = entity {
                let expected = entity.kind;
                let parent = entity
                    .parent_id
                    .as_ref()
                    .map_or_else(String::new, |id| format!(" under {id}"));
                lines.push(format!(
                    "Established {} {} ({}){}.",
                    expected.name(),
                    entity.name,
                    entity.ulid,
                    parent
                ));
                show_effects(entity.effects.as_ref(), &mut lines);
                let valid_position = position_field.is_none()
                    || position.as_ref().is_some_and(|position| {
                        expected == Kind::Span
                            && Some(&position.trail_id) == entity.parent_id.as_ref()
                    });
                if valid_position {
                    cue = Some(crate::presentation_cue::Receipt {
                        request_id: request_id.expect("correlated hike receipt"),
                        command: expected.response_command(),
                        entity_id: entity.ulid.clone(),
                        parent_id: entity.parent_id.clone(),
                        outcome: if entity.effects.is_some()
                            || position
                                .as_ref()
                                .is_some_and(|position| position.effects.is_some())
                        {
                            "committed_degraded"
                        } else {
                            "committed"
                        },
                        established_current: entity.established_current,
                        position: position.as_ref().map(|position| CuePosition {
                            expedition_id: position.expedition_id.clone(),
                            trail_id: position.trail_id.clone(),
                        }),
                    });
                }
                let membership = field(data.as_ref(), "membership");
                if valid_position
                    && matches!(
                        membership,
                        Some(Membership::Join { channel_ulid, label })
                            if channel_ulid == entity.ulid && label.as_deref().is_none_or(|label| label == entity.name)
                    )
                {
                    join = Some(Join {
                        origin,
                        focus_revision,
                        entity,
                    });
                } else {
                    invalid_access = true;
                }
            } else {
                lines.push("SledServ returned an invalid establishment receipt.".to_owned());
                lines.push(UNCONFIRMED.to_owned());
            }
        }
    }
    Reply {
        lines,
        join,
        cue,
        invalid_access,
    }
}

fn field<T: serde::de::DeserializeOwned>(data: Option<&Value>, name: &str) -> Option<T> {
    serde_json::from_value(data?.get(name)?.clone()).ok()
}

fn show_position(value: Option<&Value>, lines: &mut Vec<String>) -> Option<Position> {
    let value = value?;
    let position = serde_json::from_value::<Position>(value.clone())
        .ok()
        .filter(|position| {
            is_canonical_ulid(&position.expedition_id) && is_canonical_ulid(&position.trail_id)
        });
    if let Some(position) = &position {
        lines.push(format!(
            "Sled positioned on Trail {} in Expedition {}.",
            position.trail_id, position.expedition_id
        ));
        show_effects(position.effects.as_ref(), lines);
    } else {
        lines.push(
            "SledServ returned an invalid position receipt. Inspect sled position through /ets."
                .to_owned(),
        );
    }
    position
}

fn show_effects(effects: Option<&Effects>, lines: &mut Vec<String>) {
    if let Some(Effects::Degraded { stage, detail }) = effects {
        lines.push(format!("Workbench warning ({stage}): {detail}"));
    }
}

pub(crate) fn report_unconfirmed(ui: &UI, origin: &MsgSource) {
    report(ui, origin, &[UNCONFIRMED.to_owned()]);
}

pub(crate) fn report(ui: &UI, origin: &MsgSource, lines: &[String]) {
    let target = match origin {
        MsgSource::Chan { serv, chan } if ui.chan_tab_exists(serv, chan) => origin.to_target(),
        MsgSource::User { serv, nick } if ui.user_tab_exists(serv, nick) => origin.to_target(),
        _ => MsgTarget::Server {
            serv: origin.serv_name(),
        },
    };
    for line in lines {
        ui.add_client_msg(line, &target);
    }
}

impl Join {
    pub(super) fn apply(self, ui: &UI, client: &dyn Client) {
        let serv = self.origin.serv_name().to_owned();
        let ulid = self.entity.ulid.clone();
        ui.set_sledteam_channel_label(&serv, &ulid, self.entity.name.clone());

        // Expiry releases presentation state while JOIN intent stays in the native
        // access machinery for late membership events and any existing IRC retries.
        let reporting = Rc::new(RefCell::new(Some((ui.clone(), self))));
        access_canonical(ui, Some(client), &serv, &ulid, {
            let reporting = reporting.clone();
            move |outcome| {
                reporting.borrow_mut().take().is_some_and(|(ui, join)| {
                    let focus = matches!(
                        outcome,
                        AccessOutcome::AlreadyJoined | AccessOutcome::Joined
                    ) && ui.current_tab().as_ref() == Some(&join.origin)
                        && ui.focus_revision() == join.focus_revision;
                    join.report_access(&ui, outcome);
                    focus
                })
            }
        });
        if reporting.borrow().is_some() {
            let expiry = ui.deadline(tokio::time::Instant::now() + ACCESS_TIMEOUT);
            tokio::task::spawn_local(async move {
                let elapsed = expiry.await;
                if let Some((ui, join)) = reporting.borrow_mut().take()
                    && elapsed
                {
                    join.report_access(
                        &ui,
                        AccessOutcome::Unconfirmed("JOIN confirmation timed out."),
                    );
                    ui.draw();
                }
            });
        }
    }

    fn report_access(&self, ui: &UI, outcome: AccessOutcome) {
        let name = &self.entity.name;
        let line = match outcome {
            AccessOutcome::AlreadyJoined => format!("Already joined {name}."),
            AccessOutcome::Joined => format!("Joined {name}."),
            AccessOutcome::Refused { reason, .. } => {
                format!("Established {name}, but access was refused: {reason}")
            }
            AccessOutcome::Unsent(reason) => {
                format!("Established {name}, but JOIN could not be sent: {reason}")
            }
            AccessOutcome::Unconfirmed(reason) => {
                format!("Established {name}, but access could not be confirmed: {reason}")
            }
        };
        report(ui, &self.origin, &[line]);
    }
}

pub(crate) fn present(ui: &UI, origin: &MsgSource, reply: Reply) -> SledservReply {
    report(ui, origin, &reply.lines);
    if let Some(context) = ui
        .presentation
        .as_ref()
        .filter(|_| ui.is_managed_server(origin.serv_name()))
    {
        if let Some(cue) = reply.cue {
            context.invoke(ui, origin, cue);
        } else if reply.invalid_access {
            report(
                ui,
                origin,
                &["Presentation update could not be requested: invalid Terrain receipt.".into()],
            );
        }
        return SledservReply::Displayed;
    }
    if reply.invalid_access {
        report(ui, origin, &["Unable to join the established conversation. SledServ returned an invalid access instruction.".into()]);
    }
    reply
        .join
        .map_or(SledservReply::Displayed, SledservReply::HikeJoin)
}

#[cfg(test)]
#[path = "sledserv_hike_tests.rs"]
mod tests;
