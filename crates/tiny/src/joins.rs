//! Local JOIN focus intent. Server names identify Tiny's single live client per server;
//! transport transitions and the connection task's lifetime bound every entry.
use crate::{conn::Client, ui::UI};
#[path = "membership.rs"]
mod membership;
use libtiny_common::{ChanName, ChanNameRef};
pub(crate) use membership::{MembershipSnapshot, PartOutcome, part_control};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JoinFocus {
    Foreground,
    Background,
}

pub(crate) enum AccessOutcome {
    AlreadyJoined,
    Joined,
    Refused {
        reason: String,
        numeric: Option<u16>,
    },
    Unsent(&'static str),
    Unconfirmed(&'static str),
}

impl AccessOutcome {
    pub(crate) fn into_result(self) -> Result<(), String> {
        match self {
            Self::AlreadyJoined | Self::Joined => Ok(()),
            Self::Refused { reason, .. } => Err(reason),
            Self::Unsent(message) | Self::Unconfirmed(message) => Err(message.to_owned()),
        }
    }
}

// Completion returns whether the caller still wants focus after access succeeds.
type AccessFocus = Box<dyn FnOnce(AccessOutcome) -> bool>;

struct PendingJoin {
    focus: JoinFocus,
    access: Vec<AccessFocus>,
}

enum JoinSubmission {
    Coalesced,
    Start,
    Repeat,
}

#[derive(Default)]
struct Connection {
    token: Rc<()>,
    pending: HashMap<ChanName, PendingJoin>,
    joined: HashSet<ChanName>,
    ended: bool,
    retrying: HashSet<ChanName>,
    autojoining: HashSet<ChanName>,
    ready: bool,
    parts: HashMap<ChanName, tokio::sync::oneshot::Sender<PartOutcome>>,
}

#[derive(Clone, Default)]
pub(crate) struct JoinIntents(Rc<RefCell<HashMap<String, Connection>>>);

impl JoinIntents {
    pub(crate) fn is_joined(&self, serv: &str, channel: &ChanNameRef) -> bool {
        self.0
            .borrow()
            .get(serv)
            .is_some_and(|connection| !connection.ended && connection.joined.contains(channel))
    }

    pub(crate) fn end_connection(&self, serv: &str) {
        self.reset(serv, true);
    }

    fn reset(&self, serv: &str, ended: bool) {
        let (pending, parts) = {
            let mut connections = self.0.borrow_mut();
            let connection = connections.entry(serv.to_owned()).or_default();
            let pending = std::mem::take(&mut connection.pending);
            let parts = std::mem::take(&mut connection.parts);
            *connection = Connection {
                token: connection.token.clone(),
                ended,
                ..Connection::default()
            };
            (pending, parts)
        };
        for completion in parts.into_values() {
            let _ = completion.send(PartOutcome::Unconfirmed("Vocal is disconnected."));
        }
        for access in pending.into_values().flat_map(|join| join.access) {
            access(AccessOutcome::Unconfirmed("Vocal is disconnected."));
        }
    }

    pub(crate) fn cancel(&self, serv: &str, chan: &ChanNameRef) {
        self.finish_failure(serv, chan, || {
            AccessOutcome::Unconfirmed("Channel access was cancelled.")
        });
    }

    fn refuse(&self, serv: &str, chan: &ChanNameRef, message: &str, numeric: Option<u16>) {
        self.finish_failure(serv, chan, || AccessOutcome::Refused {
            reason: message.to_owned(),
            numeric,
        });
    }

    fn finish_failure(&self, serv: &str, chan: &ChanNameRef, outcome: impl Fn() -> AccessOutcome) {
        let pending = self.0.borrow_mut().get_mut(serv).and_then(|connection| {
            connection.retrying.remove(chan);
            connection.autojoining.remove(chan);
            connection.pending.remove(chan)
        });
        if let Some(pending) = pending {
            for complete in pending.access {
                complete(outcome());
            }
        }
    }

    fn request(&self, serv: &str, chan: &ChanNameRef, request: PendingJoin) -> JoinSubmission {
        let focus = request.focus;
        let repeat = match focus {
            JoinFocus::Foreground => JoinSubmission::Repeat,
            JoinFocus::Background => JoinSubmission::Coalesced,
        };
        let mut connections = self.0.borrow_mut();
        let connection = connections.entry(serv.to_owned()).or_default();
        if connection.joined.contains(chan) {
            connection.pending.remove(chan);
            // Preserve the existing foreground path, including its repeated JOIN send.
            return repeat;
        }
        if connection.ended {
            // Foreground commands retain their existing send behaviour while offline.
            return repeat;
        }
        if let Some(pending) = connection.pending.get_mut(chan) {
            if focus == JoinFocus::Foreground {
                pending.focus = focus;
            }
            pending.access.extend(request.access);
            // Explicit commands still send JOIN on every invocation, as before.
            return repeat;
        }
        connection.pending.insert(chan.to_owned(), request);
        if connection.autojoining.contains(chan) && focus == JoinFocus::Background {
            JoinSubmission::Coalesced
        } else {
            JoinSubmission::Start
        }
    }
}

/// A task token prevents a retiring client for the same server from clearing or
/// consuming the replacement client's intent during reconnect.
pub(crate) struct ConnectionLifetime<'a> {
    intents: &'a JoinIntents,
    serv: &'a str,
    token: Rc<()>,
}
impl<'a> ConnectionLifetime<'a> {
    pub(crate) fn begin(intents: &'a JoinIntents, serv: &'a str) -> Self {
        intents.end_connection(serv);
        let connection = Connection::default();
        let token = connection.token.clone();
        intents.0.borrow_mut().insert(serv.to_owned(), connection);
        Self {
            intents,
            serv,
            token,
        }
    }

    pub(crate) fn is_current(&self) -> bool {
        self.intents
            .0
            .borrow()
            .get(self.serv)
            .is_some_and(|connection| Rc::ptr_eq(&connection.token, &self.token))
    }
}
impl Drop for ConnectionLifetime<'_> {
    fn drop(&mut self) {
        if self.is_current() {
            self.intents.end_connection(self.serv);
        }
    }
}

pub(crate) fn join_canonical(client: &dyn Client, ui: &UI, serv: &str, ulid: &str) {
    join(
        client,
        ui,
        serv,
        &canonical_channel(ulid),
        JoinFocus::Foreground,
        None,
    );
}

fn canonical_channel(ulid: &str) -> ChanName {
    ChanName::new(format!("#{ulid}"))
}

/// Access a canonical conversation, sharing any JOIN already in flight.
pub(crate) fn access_canonical(
    ui: &UI,
    client: Option<&dyn Client>,
    serv: &str,
    ulid: &str,
    complete: impl FnOnce(AccessOutcome) -> bool + 'static,
) {
    let Some(client) =
        client.filter(|client| client.get_serv_name() == serv && client.is_nick_accepted())
    else {
        complete(AccessOutcome::Unsent("Vocal is disconnected."));
        return;
    };
    if ui
        .joins
        .0
        .borrow()
        .get(serv)
        .is_some_and(|connection| connection.ended)
    {
        complete(AccessOutcome::Unsent("Vocal is disconnected."));
        return;
    }

    let channel = canonical_channel(ulid);
    if ui.joins.part_pending(serv, &channel) {
        complete(AccessOutcome::Unsent("Channel departure is pending."));
        return;
    }
    if ui.joins.is_joined(serv, &channel) {
        ui.new_chan_tab(serv, &channel);
        if complete(AccessOutcome::AlreadyJoined) {
            ui.focus_chan_tab(serv, &channel);
        }
        return;
    }

    join(
        client,
        ui,
        serv,
        &channel,
        JoinFocus::Background,
        Some(Box::new(complete)),
    );
}

/// Explicit opt-in for callers that already have a canonical channel ULID.
/// Structured committed-creation replies use this without changing focus.
#[cfg(test)]
pub(crate) fn join_background(client: &dyn Client, ui: &UI, ulid: &str) {
    if client.is_nick_accepted() {
        join(
            client,
            ui,
            client.get_serv_name(),
            &canonical_channel(ulid),
            JoinFocus::Background,
            None,
        );
    }
}

fn join(
    client: &dyn Client,
    ui: &UI,
    serv: &str,
    channel: &ChanNameRef,
    focus: JoinFocus,
    access: Option<AccessFocus>,
) {
    if ui.joins.part_pending(serv, channel) {
        ui.add_client_err_msg(
            "Channel departure is pending.",
            &libtiny_common::MsgTarget::CurrentTab,
        );
        if let Some(complete) = access {
            complete(AccessOutcome::Unsent("Channel departure is pending."));
        }
        return;
    }
    if ui.joins.is_joined(serv, channel) && focus == JoinFocus::Background {
        ui.new_chan_tab(serv, channel);
    }
    let config = ui.get_tab_config(serv, Some(channel));
    ui.set_tab_config(serv, Some(channel), config);
    let request = PendingJoin {
        focus,
        access: access.into_iter().collect(),
    };
    match ui.joins.request(serv, channel, request) {
        JoinSubmission::Coalesced => {}
        JoinSubmission::Repeat => {
            client.join(channel);
        }
        JoinSubmission::Start => {
            if !client.join(channel) {
                ui.joins.finish_failure(serv, channel, || {
                    AccessOutcome::Unsent("Unable to queue IRC JOIN.")
                });
            }
        }
    }
}

pub(crate) fn own_join(ui: &UI, serv: &str, chan: &ChanNameRef) {
    let pending = {
        let mut connections = ui.joins.0.borrow_mut();
        let connection = connections.entry(serv.to_owned()).or_default();
        if connection.ended {
            return;
        }
        connection.joined.insert(chan.to_owned());
        connection.autojoining.remove(chan);
        connection.retrying.remove(chan);
        connection.pending.remove(chan)
    };
    ui.new_chan_tab(serv, chan);
    let startup_focus = ui.take_startup_focus(serv, chan);
    let (focus, access_focus) = match pending {
        Some(join) => {
            let mut wants_focus = false;
            for complete in join.access {
                wants_focus |= complete(AccessOutcome::Joined);
            }
            (join.focus, wants_focus)
        }
        None => (JoinFocus::Background, startup_focus.unwrap_or(true)),
    };
    if focus == JoinFocus::Foreground || access_focus {
        ui.focus_chan_tab(serv, chan);
    }
}

pub(crate) fn observe_event(ui: &UI, client: &dyn Client, event: &libtiny_client::Event) {
    use libtiny_client::Event;
    use libtiny_wire::{Cmd, Pfx};
    let serv = client.get_serv_name();
    match event {
        Event::ResolvingHost
        | Event::Disconnected
        | Event::ConnectionClosed
        | Event::RegistrationFailed(_) => {
            ui.joins.end_connection(serv);
            ui.cancel_history(serv);
        }
        Event::Connected => {
            crate::sledserv::catalogue::invalidate_server(ui, serv);
            ui.joins.reset(serv, false);
        }
        Event::AutoJoining(channels) => {
            ui.joins.autojoining(serv, channels);
        }
        // This event also reports retry progress. Only the exhausted-retries message is final.
        Event::ChannelJoinError { chan, msg }
            if msg == &format!("Unable to join {}.", chan.display()) =>
        {
            ui.joins.refuse(serv, chan, msg, None);
        }
        Event::ChannelJoinError { chan, .. } => {
            ui.joins
                .0
                .borrow_mut()
                .entry(serv.to_owned())
                .or_default()
                .retrying
                .insert(chan.clone());
        }
        Event::Msg(msg) => match &msg.cmd {
            Cmd::Reply {
                num: num @ (403 | 405 | 407 | 437 | 471 | 473 | 474 | 475 | 476 | 479 | 489 | 442),
                params,
            } if params.len() >= 3 => {
                let chan = ChanNameRef::new(&params[1]);
                if !membership::part_reply(ui, serv, chan, *num, &params[2]) && *num != 442 {
                    ui.joins.refuse(serv, chan, &params[2], Some(*num));
                }
            }
            // Retry progress is emitted before the original numeric. A dynamic JOIN with
            // no retry scheduled is terminal; an active NickServ retry retains its intent.
            Cmd::Reply { num: 477, params } if params.len() >= 3 => {
                let chan = ChanNameRef::new(&params[1]);
                let retrying = ui
                    .joins
                    .0
                    .borrow()
                    .get(serv)
                    .is_some_and(|connection| connection.retrying.contains(chan));
                if !retrying {
                    ui.joins.refuse(serv, chan, &params[2], Some(477));
                }
            }
            Cmd::Other { cmd, params }
                if cmd.eq_ignore_ascii_case("KICK")
                    && params.len() >= 2
                    && params[1] == client.get_nick() =>
            {
                let chan = ChanNameRef::new(&params[0]);
                membership::own_departure(ui, serv, chan, None);
            }
            Cmd::PART { chan, msg: reason }
                if matches!(&msg.pfx,
                Some(Pfx::User { nick, .. }) | Some(Pfx::Ambiguous(nick))
                    if nick == &client.get_nick()) =>
            {
                membership::own_departure(ui, serv, chan, reason.as_deref());
            }
            Cmd::ERROR { .. } => {
                crate::sledserv::catalogue::invalidate_server(ui, serv);
                ui.joins.end_connection(serv);
                ui.cancel_history(serv);
            }
            _ => {}
        },
        _ => {}
    }
}

#[cfg(test)]
#[path = "joins_tests.rs"]
mod tests;
