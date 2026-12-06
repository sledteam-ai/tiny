//! Local JOIN focus intent. Server names identify Tiny's single live client per server;
//! transport transitions and the connection task's lifetime bound every entry.
use crate::{conn::Client, ui::UI};
use libtiny_common::{ChanName, ChanNameRef};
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

// Completion returns whether the caller still wants focus after access succeeds.
type AccessFocus = Box<dyn FnOnce(Result<(), String>) -> bool>;

struct PendingJoin {
    focus: JoinFocus,
    access: Option<AccessFocus>,
}

#[derive(Default)]
struct Connection {
    token: Rc<()>,
    pending: HashMap<ChanName, PendingJoin>,
    joined: HashSet<ChanName>,
    ended: bool,
    retrying: HashSet<ChanName>,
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
        let pending = {
            let mut connections = self.0.borrow_mut();
            let connection = connections.entry(serv.to_owned()).or_default();
            let pending = std::mem::take(&mut connection.pending);
            *connection = Connection {
                token: connection.token.clone(),
                ended,
                ..Connection::default()
            };
            pending
        };
        for access in pending.into_values().filter_map(|join| join.access) {
            access(Err("Vocal is disconnected.".into()));
        }
    }

    pub(crate) fn cancel(&self, serv: &str, chan: &ChanNameRef) {
        self.fail(serv, chan, "Channel access was cancelled.");
    }

    fn fail(&self, serv: &str, chan: &ChanNameRef, message: &str) {
        let access = self.0.borrow_mut().get_mut(serv).and_then(|connection| {
            connection.retrying.remove(chan);
            connection.pending.remove(chan).and_then(|join| join.access)
        });
        if let Some(access) = access {
            access(Err(message.to_owned()));
        }
    }

    fn request(&self, serv: &str, chan: &ChanNameRef, request: PendingJoin) -> bool {
        let focus = request.focus;
        let mut connections = self.0.borrow_mut();
        let connection = connections.entry(serv.to_owned()).or_default();
        if connection.joined.contains(chan) {
            connection.pending.remove(chan);
            // Preserve the existing foreground path, including its repeated JOIN send.
            return focus == JoinFocus::Foreground;
        }
        if connection.ended {
            // Foreground commands retain their existing send behaviour while offline.
            return focus == JoinFocus::Foreground;
        }
        if let Some(pending) = connection.pending.get_mut(chan) {
            if focus == JoinFocus::Foreground {
                pending.focus = focus;
            }
            if request.access.is_some() {
                // A new dialog may adopt the same in-flight JOIN after Escape.
                pending.access = request.access;
            }
            // Explicit commands still send JOIN on every invocation, as before.
            return focus == JoinFocus::Foreground;
        }
        connection.pending.insert(chan.to_owned(), request);
        true
    }
}

/// A task token prevents a retiring client for the same server from clearing or
/// consuming the replacement client's intent after /close followed by /connect.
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
    complete: impl FnOnce(Result<(), String>) -> bool + 'static,
) {
    let Some(client) = client.filter(|client| client.is_nick_accepted()) else {
        complete(Err("Vocal is disconnected.".into()));
        return;
    };
    if ui
        .joins
        .0
        .borrow()
        .get(serv)
        .is_some_and(|connection| connection.ended)
    {
        complete(Err("Vocal is disconnected.".into()));
        return;
    }

    let channel = canonical_channel(ulid);
    if ui.joins.is_joined(serv, &channel) {
        ui.new_chan_tab(serv, &channel);
        if complete(Ok(())) {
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
    if ui.joins.is_joined(serv, channel) && focus == JoinFocus::Background {
        ui.new_chan_tab(serv, channel);
    }
    let config = ui.get_tab_config(serv, Some(channel));
    ui.set_tab_config(serv, Some(channel), config);
    if ui
        .joins
        .request(serv, channel, PendingJoin { focus, access })
    {
        client.join(channel);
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
        connection.retrying.remove(chan);
        connection.pending.remove(chan)
    };
    ui.new_chan_tab(serv, chan);
    let (focus, access_focus) = match pending {
        Some(join) => (
            join.focus,
            join.access.is_some_and(|complete| complete(Ok(()))),
        ),
        None => (JoinFocus::Foreground, false),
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
            ui.joins.reset(serv, false);
        }
        // This event also reports retry progress. Only the exhausted-retries message is final.
        Event::ChannelJoinError { chan, msg }
            if msg == &format!("Unable to join {}.", chan.display()) =>
        {
            ui.joins.fail(serv, chan, msg);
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
                num: 403 | 405 | 407 | 437 | 471 | 473 | 474 | 475 | 476 | 479 | 489,
                params,
            } if params.len() >= 3 => {
                ui.joins
                    .fail(serv, ChanNameRef::new(&params[1]), &params[2]);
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
                    ui.joins.fail(serv, chan, &params[2]);
                }
            }
            Cmd::Other { cmd, params }
                if cmd.eq_ignore_ascii_case("KICK")
                    && params.len() >= 2
                    && params[1] == client.get_nick() =>
            {
                let chan = ChanNameRef::new(&params[0]);
                if let Some(connection) = ui.joins.0.borrow_mut().get_mut(serv) {
                    connection.joined.remove(chan);
                }
                ui.joins.cancel(serv, chan);
                ui.cancel_channel_history(serv, chan);
            }
            Cmd::PART { chan, .. }
                if matches!(&msg.pfx,
                Some(Pfx::User { nick, .. }) | Some(Pfx::Ambiguous(nick))
                    if nick == &client.get_nick()) =>
            {
                if let Some(connection) = ui.joins.0.borrow_mut().get_mut(serv) {
                    connection.joined.remove(chan.as_ref());
                }
                ui.joins.cancel(serv, chan);
                ui.cancel_channel_history(serv, chan);
            }
            Cmd::ERROR { .. } => {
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
