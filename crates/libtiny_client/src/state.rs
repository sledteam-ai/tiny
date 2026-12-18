#![allow(clippy::get_first, clippy::zero_prefixed_literal)]

#[path = "capabilities.rs"]
mod capabilities;
#[path = "state_events.rs"]
mod events;
pub(super) use capabilities::Registration;

use crate::{Cmd, Event, ServerInfo};
use crate::{SASLAuth, utils};
use libtiny_common::{ChanName, ChanNameRef};
use libtiny_wire as wire;
use libtiny_wire::{Msg, Pfx};

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use tokio::sync::mpsc::{Receiver, Sender};
use tokio::time::{Duration, timeout};
use tokio_stream::{StreamExt, wrappers::ReceiverStream};

#[derive(Clone)]
pub struct State {
    inner: Rc<RefCell<StateInner>>,
}

impl State {
    pub(crate) fn new(server_info: ServerInfo) -> State {
        State {
            inner: Rc::new(RefCell::new(StateInner::new(server_info))),
        }
    }

    pub(crate) fn set_registration(&self, registration: Option<Registration>) {
        self.inner.borrow_mut().registration = registration;
    }

    pub(crate) fn registration_error(&self, msg: &Msg) -> Option<String> {
        self.inner.borrow().registration_error(msg)
    }

    pub(crate) fn reset(&self) {
        self.inner.borrow_mut().reset()
    }

    pub(crate) fn mark_disconnected(&self) {
        self.inner.borrow_mut().nick_accepted = false;
    }

    pub(crate) fn send_ping(&self, snd_irc_msg: &mut Sender<String>) {
        self.inner.borrow_mut().send_ping(snd_irc_msg)
    }

    pub(crate) fn update(
        &self,
        msg: &mut Msg,
        snd_ev: &mut Sender<Event>,
        snd_irc_msg: &mut Sender<String>,
    ) {
        self.inner.borrow_mut().update(msg, snd_ev, snd_irc_msg);
    }

    pub(crate) fn introduce(&self, snd_irc_msg: &mut Sender<String>) {
        self.inner.borrow_mut().introduce(snd_irc_msg)
    }

    // FIXME: This allocates a new String
    pub(crate) fn get_nick(&self) -> String {
        self.inner.borrow().current_nick.clone()
    }

    // FIXME: Maybe use RwLock instead of Mutex
    pub(crate) fn is_nick_accepted(&self) -> bool {
        self.inner.borrow().nick_accepted
    }

    pub(crate) fn get_usermask(&self) -> Option<String> {
        self.inner.borrow().usermask.clone()
    }

    pub(crate) fn multiline_limits(&self) -> Option<(usize, usize)> {
        self.inner.borrow().multiline_limits()
    }

    pub(crate) fn history_ready(&self) -> bool {
        let state = self.inner.borrow();
        state.batch_negotiated && state.multiline_negotiated && state.history_caps.ready()
    }

    pub(crate) fn echo_message(&self) -> bool {
        self.inner.borrow().echo_message
    }

    pub(crate) fn is_nickserv_ident_echo(&self, message: &Msg) -> bool {
        let inner = self.inner.borrow();
        let Some(password) = &inner.nickserv_ident else {
            return false;
        };
        matches!(
            (&message.cmd, &message.pfx),
            (wire::Cmd::PRIVMSG { target: wire::MsgTarget::User(target), msg, .. },
                Some(Pfx::User { nick, .. } | Pfx::Ambiguous(nick)))
                if target.eq_ignore_ascii_case("nickserv")
                    && nick.eq_ignore_ascii_case(&inner.current_nick)
                    && msg.strip_prefix("identify ") == Some(password)
        )
    }

    pub(crate) fn next_batch_reference(&self) -> String {
        self.inner.borrow_mut().next_batch_reference()
    }

    pub(crate) fn set_away(&self, msg: Option<&str>) {
        self.inner.borrow_mut().away_status = msg.map(str::to_owned);
    }

    pub(crate) fn get_chan_nicks(&self, chan: &ChanNameRef) -> Vec<String> {
        self.inner.borrow().get_chan_nicks(chan)
    }

    pub(crate) fn leave_channel(
        &self,
        msg_chan: &mut Sender<Cmd>,
        chan: &ChanNameRef,
        reason: Option<String>,
    ) -> bool {
        self.inner
            .borrow_mut()
            .leave_channel(msg_chan, chan, reason)
    }

    pub(crate) fn kill_join_tasks(&self) {
        self.inner.borrow_mut().kill_join_tasks();
    }
}

struct StateInner {
    /// Nicks to try, in this order.
    nicks: Vec<String>,

    /// NickServ password
    nickserv_ident: Option<String>,

    /// An index to `nicks`. When out of range we add `current_nick_idx - nicks.length()`
    /// underscores to the last nick in `nicks`
    current_nick_idx: usize,

    /// A cache of current nick, to avoid allocating new nicks when inventing new nicks with
    /// underscores.
    current_nick: String,

    /// Currently joined channels. Every channel we join will be added here to be able to re-join
    /// automatically on reconnect and channels we leave will be removed.
    ///
    /// This would be a `HashMap<String, ..>` but we want to join channels in the order the user
    /// specified, so using a `Vec`.
    ///
    /// TODO: I'm not sure if this is necessary. Why not just create channel tabs in the specified
    /// order, in TUI?
    chans: Vec<Chan>,

    /// Away reason if away mode is on. `None` otherwise.
    away_status: Option<String>,

    /// servername to be used in PING messages. Read from 002 RPL_YOURHOST. `None` until 002.
    servername: Option<String>,

    /// Our usermask given by the server. Currently only parsed after a JOIN, reply 396.
    ///
    /// Note that RPL_USERHOST (302) does not take cloaks into account, so we don't parse USERHOST
    /// responses to set this field.
    usermask: Option<String>,

    /// Do we have a nick yet? Try another nick on ERR_NICKNAMEINUSE (433) until we've got a nick.
    nick_accepted: bool,

    /// Server information
    server_info: ServerInfo,

    /// Connection-scoped IRCv3 capability negotiation state.
    cap_ls: Vec<String>,
    registration: Option<Registration>,
    required_acknowledged: bool,
    history_caps: capabilities::HistoryCaps,
    advertised_multiline_limits: Option<(usize, usize)>,
    batch_negotiated: bool,
    echo_message: bool,
    multiline_negotiated: bool,
    introduced: bool,

    /// Monotonically increasing on this client, including across reconnects.
    next_batch_reference: u64,
}

#[derive(Debug)]
struct Chan {
    /// Name of the channel
    name: ChanName,
    /// Set of nicknames in channel
    nicks: HashSet<String>,
    /// Channel joined state
    join_state: JoinState,
    /// Join attempts
    join_attempts: u8,
    part_pending: bool,
}

/// State transitions:
///    NotJoined -> Joining: When we get 477 for the channel
///    NotJoined -> Joined: When we get a JOIN message for the channel on first attempt
///    Joining -> Joined: When we get a JOIN message for the channel
///    Joining -> NotJoined: Connection reset
///    Joined -> NotJoined: Connection reset
///    Joined -> Joining: Unexpected/Invalid state
#[derive(Debug)]
enum JoinState {
    /// Initial state for Chan
    NotJoined,
    /// In the process of joining the channel
    Joining {
        /// Sender to kill the retry task if tab is closed
        stop_task: Sender<()>,
    },
    /// Successfully joined the channel
    Joined,
}

const MAX_JOIN_RETRIES: u8 = 3;

impl Chan {
    fn new(name: ChanName) -> Chan {
        Chan {
            name,
            nicks: HashSet::new(),
            join_state: JoinState::NotJoined,
            join_attempts: MAX_JOIN_RETRIES,
            part_pending: false,
        }
    }

    fn with_nicks(name: ChanName, nicks: HashSet<String>) -> Chan {
        Chan {
            name,
            nicks,
            join_state: JoinState::NotJoined,
            join_attempts: MAX_JOIN_RETRIES,
            part_pending: false,
        }
    }

    fn reset(&mut self) {
        self.nicks.clear();
        self.join_state = JoinState::NotJoined;
        self.join_attempts = MAX_JOIN_RETRIES;
        self.part_pending = false;
    }

    fn set_joining(&mut self, stop_task: Sender<()>) {
        self.join_state = JoinState::Joining { stop_task }
    }

    /// Uses a retry.
    /// Returns number of retries left or None.
    fn retry_join(&mut self) -> Option<u8> {
        match self.join_attempts {
            0 => None,
            _ => {
                self.join_attempts -= 1;
                Some(self.join_attempts)
            }
        }
    }
}

impl StateInner {
    fn new(server_info: ServerInfo) -> StateInner {
        let current_nick = server_info.nicks[0].to_owned();
        let chans = server_info
            .auto_join
            .iter()
            .map(|s| Chan::new(s.to_owned()))
            .collect();
        StateInner {
            nicks: server_info.nicks.clone(),
            nickserv_ident: server_info.nickserv_ident.clone(),
            current_nick_idx: 0,
            current_nick,
            chans,
            away_status: None,
            servername: None,
            usermask: None,
            nick_accepted: false,
            cap_ls: Vec::new(),
            registration: None,
            required_acknowledged: false,
            history_caps: Default::default(),
            advertised_multiline_limits: None,
            batch_negotiated: false,
            echo_message: false,
            multiline_negotiated: false,
            introduced: false,
            next_batch_reference: 1,
            server_info,
        }
    }

    fn reset(&mut self) {
        self.nick_accepted = false;
        self.nicks.clone_from(&self.server_info.nicks);
        self.current_nick_idx = 0;
        if let Some(registration) = self.registration {
            self.current_nick = (registration.nickname)();
        } else {
            self.current_nick.clone_from(&self.nicks[0]);
        }
        // Only reset the values here; the key set will be used to join channels
        for chan in &mut self.chans {
            chan.reset();
        }
        self.servername = None;
        self.usermask = None;
        self.cap_ls.clear();
        self.required_acknowledged = false;
        self.history_caps = Default::default();
        self.advertised_multiline_limits = None;
        self.batch_negotiated = false;
        self.echo_message = false;
        self.multiline_negotiated = false;
        self.introduced = false;
    }

    fn send_ping(&mut self, snd_irc_msg: &mut Sender<String>) {
        if let Some(ref servername) = self.servername {
            snd_irc_msg.try_send(wire::ping(servername)).unwrap();
        }
    }

    fn introduce(&mut self, snd_irc_msg: &mut Sender<String>) {
        if self.introduced {
            return;
        }
        self.introduced = true;
        if let Some(ref pass) = self.server_info.pass {
            snd_irc_msg.try_send(wire::pass(pass)).unwrap();
        }
        snd_irc_msg
            .try_send(wire::nick(&self.current_nick))
            .unwrap();
        let default_user = if self.registration.is_some() {
            &self.current_nick
        } else {
            &self.nicks[0]
        };
        let user = self.server_info.user.as_ref().unwrap_or(default_user);
        snd_irc_msg
            .try_send(wire::user(user, &self.server_info.realname))
            .unwrap();
    }

    fn multiline_limits(&self) -> Option<(usize, usize)> {
        if self.batch_negotiated && self.multiline_negotiated {
            self.advertised_multiline_limits
        } else {
            None
        }
    }

    fn next_batch_reference(&mut self) -> String {
        let reference = format!("tiny{}", self.next_batch_reference);
        self.next_batch_reference = self.next_batch_reference.wrapping_add(1).max(1);
        reference
    }

    fn get_next_nick(&mut self) -> &str {
        if let Some(registration) = self.registration {
            self.current_nick = (registration.nickname)();
            return &self.current_nick;
        }
        self.current_nick_idx += 1;
        // debug!("current_nick_idx: {}", self.current_nick_idx);
        if self.current_nick_idx >= self.nicks.len() {
            let n_underscores = self.current_nick_idx - self.nicks.len() + 1;
            let mut new_nick = self.nicks.last().unwrap().to_string();
            for _ in 0..n_underscores {
                new_nick.push('_');
            }
            self.current_nick = new_nick;
        } else {
            self.current_nick
                .clone_from(&self.nicks[self.current_nick_idx]);
        }
        &self.current_nick
    }

    fn get_chan_nicks(&self, chan: &ChanNameRef) -> Vec<String> {
        match utils::find_idx(&self.chans, |c| c.name == *chan) {
            None => {
                error!("Could not find channel index in get_chan_nicks.");
                vec![]
            }
            Some(chan_idx) => {
                let mut nicks = self.chans[chan_idx]
                    .nicks
                    .iter()
                    .cloned()
                    .collect::<Vec<String>>();
                nicks.sort_unstable_by(|a, b| {
                    a.to_lowercase().partial_cmp(&b.to_lowercase()).unwrap()
                });
                nicks
            }
        }
    }

    /// If channel is in Joining state cancel Joining task, otherwise sent part message
    fn leave_channel(
        &mut self,
        msg_chan: &mut Sender<Cmd>,
        chan: &ChanNameRef,
        reason: Option<String>,
    ) -> bool {
        if let Some(idx) = utils::find_idx(&self.chans, |c| c.name == *chan) {
            let state = &mut self.chans[idx];
            match &mut state.join_state {
                JoinState::NotJoined => {}
                JoinState::Joining { stop_task, .. } => {
                    debug!("Aborting task to retry joining {}", chan.display());
                    let _ = stop_task.try_send(());
                }
                JoinState::Joined => {
                    if msg_chan
                        .try_send(Cmd::Msg(wire::part(chan, reason)))
                        .is_ok()
                    {
                        state.part_pending = true;
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Kills all tasks that are trying to join channels
    fn kill_join_tasks(&mut self) {
        for chan in &mut self.chans {
            if let JoinState::Joining { stop_task } = &mut chan.join_state {
                let _ = stop_task.try_send(());
            }
        }
    }
}

async fn retry_channel_join(
    channel: ChanName,
    snd_irc_msg: Sender<String>,
    rcv_abort: Receiver<()>,
) {
    debug!("Attempting to re-join channel {}", channel.display());

    let mut rcv_abort = ReceiverStream::new(rcv_abort).fuse();

    // Send join message after timeout. Ok means channel tab was closed.
    if timeout(Duration::from_secs(10), rcv_abort.next())
        .await
        .is_err()
    {
        // Send join message
        snd_irc_msg
            .try_send(wire::join(std::iter::once(channel.as_ref())))
            .unwrap();
    }
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
