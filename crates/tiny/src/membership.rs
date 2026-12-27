//! Control operations share the connection's existing JOIN intent table. Timed-out
//! requests leave their intent in place until an IRC event or connection reset.
use super::JoinIntents;
use crate::{sledteam_session::is_canonical_ulid, ui::UI};
use libtiny_client::Client;
use libtiny_common::{ChanName, ChanNameRef};
use serde::Serialize;
use tokio::sync::oneshot;

#[derive(Debug)]
pub(crate) enum PartOutcome {
    Parted,
    AlreadyAbsent,
    Busy,
    Unsent(&'static str),
    Unconfirmed(&'static str),
    Refused { numeric: u16, reason: String },
}

#[derive(Serialize)]
pub(crate) struct MembershipSnapshot {
    connection: &'static str,
    nick: Option<String>,
    confirmed_channels: Vec<String>,
    confirmed_terrain: Vec<String>,
    pending_joins: Vec<String>,
    pending_parts: Vec<String>,
}

impl JoinIntents {
    pub(super) fn autojoining(&self, serv: &str, channels: &[ChanName]) {
        let mut connections = self.0.borrow_mut();
        let connection = connections.entry(serv.to_owned()).or_default();
        if !connection.ended {
            connection.ready = true;
            connection.autojoining.extend(
                channels
                    .iter()
                    .filter(|chan| !connection.joined.contains(*chan))
                    .cloned(),
            );
        }
    }

    pub(crate) fn ready(&self, client: &Client) -> bool {
        client.is_nick_accepted()
            && self
                .0
                .borrow()
                .get(client.get_serv_name())
                .is_some_and(|connection| connection.ready && !connection.ended)
    }

    pub(crate) fn pending(&self, serv: &str, chan: &ChanNameRef) -> bool {
        self.0.borrow().get(serv).is_some_and(|connection| {
            connection.pending.contains_key(chan)
                || connection.autojoining.contains(chan)
                || connection.parts.contains_key(chan)
        })
    }

    pub(super) fn part_pending(&self, serv: &str, chan: &ChanNameRef) -> bool {
        self.0
            .borrow()
            .get(serv)
            .is_some_and(|connection| connection.parts.contains_key(chan))
    }

    pub(crate) fn snapshot(&self, ui: &UI, client: &Client) -> MembershipSnapshot {
        let serv = client.get_serv_name();
        let connections = self.0.borrow();
        let available = self.ready(client);
        let mut snapshot = MembershipSnapshot {
            connection: if available {
                "connected"
            } else {
                "unavailable"
            },
            nick: available.then(|| client.get_nick()),
            confirmed_channels: Vec::new(),
            confirmed_terrain: Vec::new(),
            pending_joins: Vec::new(),
            pending_parts: Vec::new(),
        };
        if available && let Some(connection) = connections.get(serv) {
            snapshot.confirmed_channels = names(connection.joined.iter());
            snapshot.confirmed_terrain =
                names(connection.joined.iter().filter(|c| ui.is_terrain(serv, c)));
            snapshot.pending_joins =
                names(connection.pending.keys().chain(&connection.autojoining));
            snapshot.pending_parts = names(connection.parts.keys());
        }
        snapshot
    }
}

fn names<'a>(channels: impl Iterator<Item = &'a ChanName>) -> Vec<String> {
    let mut names = channels
        .map(|chan| {
            let name = chan.display().to_ascii_uppercase();
            if name.strip_prefix('#').is_some_and(is_canonical_ulid) {
                name
            } else {
                chan.display().to_owned()
            }
        })
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

pub(crate) fn part_control(
    ui: &UI,
    client: &mut Client,
    chan: &ChanNameRef,
) -> Result<oneshot::Receiver<PartOutcome>, PartOutcome> {
    let serv = client.get_serv_name().to_owned();
    if !ui.joins.ready(client) {
        return Err(PartOutcome::Unsent("Vocal is unavailable."));
    }
    if ui.joins.pending(&serv, chan) {
        return Err(PartOutcome::Busy);
    }
    if !ui.joins.is_joined(&serv, chan) {
        // An absent membership may still have a tab left by a previous disconnect.
        ui.close_chan_tab(&serv, chan);
        return Err(PartOutcome::AlreadyAbsent);
    }
    if !client.try_part(chan, None) {
        return Err(PartOutcome::Unsent("Unable to queue IRC PART."));
    }
    let (send, receive) = oneshot::channel();
    ui.joins
        .0
        .borrow_mut()
        .get_mut(&serv)
        .unwrap()
        .parts
        .insert(chan.to_owned(), send);
    Ok(receive)
}

pub(super) fn own_departure(ui: &UI, serv: &str, chan: &ChanNameRef, part_reason: Option<&str>) {
    // Vocal uses a native own-nick PART for retirement. Only this exact
    // reason on a managed, recognised Terrain address ends the conversation.
    let concluded = part_reason == Some("Span conclusion")
        && ui.is_terrain(serv, chan)
        && chan
            .display()
            .strip_prefix('#')
            .is_some_and(is_canonical_ulid);
    let departure = ui
        .joins
        .0
        .borrow_mut()
        .get_mut(serv)
        .and_then(|connection| {
            connection.joined.remove(chan);
            connection.parts.remove(chan)
        });
    ui.joins.cancel(serv, chan);
    ui.cancel_channel_history(serv, chan);
    if concluded || departure.is_some() {
        ui.close_chan_tab(serv, chan);
    } else {
        crate::sledserv::catalogue::invalidate_channel(ui, serv, chan);
    }
    if let Some(complete) = departure {
        let _ = complete.send(PartOutcome::Parted);
    }
}

pub(super) fn part_reply(
    ui: &UI,
    serv: &str,
    chan: &ChanNameRef,
    numeric: u16,
    reason: &str,
) -> bool {
    if !ui.joins.part_pending(serv, chan) {
        return false;
    }
    if matches!(numeric, 403 | 442) {
        own_departure(ui, serv, chan, None);
    } else if let Some(complete) = ui
        .joins
        .0
        .borrow_mut()
        .get_mut(serv)
        .and_then(|connection| connection.parts.remove(chan))
    {
        let _ = complete.send(PartOutcome::Refused {
            numeric,
            reason: reason.to_owned(),
        });
    }
    true
}
