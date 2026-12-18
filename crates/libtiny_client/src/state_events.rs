//! Apply IRC messages to the connection and Channel state.

use super::*;

impl StateInner {
    pub(super) fn update(
        &mut self,
        msg: &mut Msg,
        snd_ev: &mut Sender<Event>,
        snd_irc_msg: &mut Sender<String>,
    ) {
        let Msg { pfx, cmd, .. } = msg;

        use wire::Cmd::*;
        match cmd {
            // PING: Send PONG
            PING { server } => {
                snd_irc_msg.try_send(wire::pong(server)).unwrap();
            }

            // JOIN: If this is us then update usermask if possible, create the channel state. If
            // someone else add the nick to channel.
            JOIN { chan } => {
                match pfx {
                    Some(Pfx::User { nick, user }) if nick == &self.current_nick => {
                        // Set usermask
                        let usermask = format!("{nick}!{user}");
                        self.usermask = Some(usermask);
                    }
                    _ => {}
                }

                match pfx {
                    Some(Pfx::User { nick, .. }) | Some(Pfx::Ambiguous(nick)) => {
                        if nick == &self.current_nick {
                            // We joined a channel, initialize channel state
                            match utils::find_idx(&self.chans, |c| &c.name == chan) {
                                None => {
                                    let mut chan = Chan::new(chan.to_owned());
                                    // Since nick was found in the prefix, we are in the channel
                                    chan.join_state = JoinState::Joined;
                                    self.chans.push(chan);
                                }
                                Some(chan_idx) => {
                                    // This happens because we initialize channel states for channels
                                    // that we will join on connection when the client is first created
                                    let chan = &mut self.chans[chan_idx];
                                    chan.join_state = JoinState::Joined;
                                    chan.nicks.clear();
                                }
                            }
                        } else {
                            match utils::find_idx(&self.chans, |c| &c.name == chan) {
                                Some(chan_idx) => {
                                    self.chans[chan_idx]
                                        .nicks
                                        .insert(wire::drop_nick_prefix(nick).to_owned());
                                }
                                None => {
                                    debug!("Can't find channel state for JOIN: {cmd:?}");
                                }
                            }
                        }
                    }
                    Some(Pfx::Server(_)) | None => {}
                }
            }

            // PART: If this is us remove the channel state. Otherwise remove the nick from the
            // channel.
            PART { chan, .. } => match pfx {
                Some(Pfx::User { nick, .. }) | Some(Pfx::Ambiguous(nick)) => {
                    if nick == &self.current_nick {
                        match utils::find_idx(&self.chans, |c| &c.name == chan) {
                            None => {
                                debug!("Can't find channel state: {}", chan.display());
                            }
                            Some(chan_idx) => {
                                self.chans.remove(chan_idx);
                            }
                        }
                    } else {
                        match utils::find_idx(&self.chans, |c| &c.name == chan) {
                            Some(chan_idx) => {
                                self.chans[chan_idx]
                                    .nicks
                                    .remove(wire::drop_nick_prefix(nick));
                            }
                            None => {
                                debug!("Can't find channel state for PART: {cmd:?}");
                            }
                        }
                    }
                }
                Some(Pfx::Server(_)) | None => {}
            },

            Other { cmd, params }
                if self.registration.is_some()
                    && cmd.eq_ignore_ascii_case("KICK")
                    && params.len() >= 2
                    && params[1] == self.current_nick =>
            {
                self.chans
                    .retain(|chan| chan.name.as_ref() != ChanNameRef::new(&params[0]));
            }

            // QUIT: Update the `chans` field for the channels that the user was in
            QUIT { chans, .. } => {
                let nick = match pfx {
                    Some(Pfx::User { nick, .. }) | Some(Pfx::Ambiguous(nick)) => nick,
                    Some(Pfx::Server(_)) | None => {
                        return;
                    }
                };
                for chan in self.chans.iter_mut() {
                    if chan.nicks.contains(nick) {
                        chans.push(chan.name.to_owned());
                        chan.nicks.remove(nick);
                    }
                }
            }

            // 396: Try to set usermask.
            Reply { num: 396, params } => {
                // :hobana.freenode.net 396 osa1 haskell/developer/osa1
                // :is now your hidden host (set by services.)
                if params.len() == 3 {
                    let usermask =
                        format!("{}!~{}@{}", self.current_nick, self.nicks[0], params[1]);
                    self.usermask = Some(usermask);
                }
            }

            // Reply 477 when user needs to be identified with NickServ to join a channel
            // ex. Reply { num: 477, params: ["<your_nick>", "<channel name>", "<Server reply message>"] }
            Reply { num: 477, params } => {
                // Only try to automatically rejoin if nickserv_ident is configured
                if let (Some(channel), Some(msg_477)) = (params.get(1), params.get(2)) {
                    let channel = ChanNameRef::new(channel);
                    snd_ev
                        .try_send(Event::Msg(wire::Msg {
                            tags: Vec::new(),
                            pfx: pfx.clone(),
                            cmd: wire::Cmd::PRIVMSG {
                                ctcp: None,
                                is_notice: true,
                                msg: msg_477.clone(),
                                target: wire::MsgTarget::Chan(channel.to_owned()),
                            },
                        }))
                        .unwrap();
                    // Get channel name from params
                    if self.nickserv_ident.is_some() {
                        // Helper for creating an event
                        let create_message = |msg: String| Event::ChannelJoinError {
                            chan: channel.to_owned(),
                            msg,
                        };
                        // Find channel in self.chans
                        if let Some(idx) = utils::find_idx(&self.chans, |c| c.name == *channel) {
                            let chan = &mut self.chans[idx];
                            // Retry joining channel if retries are available
                            if let Some(retries) = chan.retry_join() {
                                let retry_msg = format!(
                                    "Attempting to rejoin {} in 10 seconds... ({}/{})",
                                    channel.display(),
                                    MAX_JOIN_RETRIES - retries,
                                    MAX_JOIN_RETRIES
                                );
                                snd_ev.try_send(create_message(retry_msg)).unwrap();
                                let snd_irc_msg = snd_irc_msg.clone();
                                // Spawn task and delay rejoin to give NickServ time to identify nick
                                let (snd_abort, rcv_abort) = tokio::sync::mpsc::channel(1);
                                match &mut chan.join_state {
                                    JoinState::NotJoined => chan.set_joining(snd_abort),
                                    JoinState::Joining { stop_task, .. } => *stop_task = snd_abort,
                                    JoinState::Joined => {
                                        error!("Unexpected JoinState for channel.");
                                        return;
                                    }
                                }
                                tokio::task::spawn_local(retry_channel_join(
                                    channel.to_owned(),
                                    snd_irc_msg,
                                    rcv_abort,
                                ));
                            } else {
                                // No more retries
                                let no_retries_msg =
                                    format!("Unable to join {}.", channel.display());
                                snd_ev.try_send(create_message(no_retries_msg)).unwrap();
                            }
                        } else {
                            warn!("Could not find channel in server state channel list.");
                        }
                    } else {
                        debug!("Received 477 reply but nickserv_ident is not configured.");
                    }
                } else {
                    warn!("Could not parse 477 reply: {cmd:?}");
                }
            }

            // 302: Try to set usermask.
            Reply { num: 302, params } => {
                // 302 RPL_USERHOST
                // :ircd.stealth.net 302 yournick :syrk=+syrk@millennium.stealth.net
                //
                // We know there will be only one nick because /userhost cmd sends
                // one parameter (our nick)
                //
                // Example args: ["osa1", "osa1=+omer@moz-s8a.9ac.93.91.IP "]

                let param = &params[1];
                match param.find('=') {
                    None => {
                        warn!("Could not parse 302 RPL_USERHOST to set usermask.");
                    }
                    Some(mut i) => {
                        if param.as_bytes().get(i + 1) == Some(&b'+')
                            || param.as_bytes().get(i + 1) == Some(&b'-')
                        {
                            i += 1;
                        }
                        let usermask = param[i..].trim();
                        self.usermask = Some(usermask.to_owned());
                    }
                }
            }

            // RPL_WELCOME: Start introduction sequence and NickServ authentication.
            Reply { num: 001, .. } => {
                snd_ev.try_send(Event::Connected).unwrap();
                snd_ev
                    .try_send(Event::NickChange {
                        new_nick: self.current_nick.clone(),
                    })
                    .unwrap();
                self.nick_accepted = true;
                if let Some(ref pwd) = self.nickserv_ident {
                    snd_irc_msg
                        .try_send(wire::privmsg("NickServ", &format!("identify {pwd}")))
                        .unwrap();
                }
            }

            // RPL_YOURHOST: Set servername
            Reply { num: 002, params } => {
                // 002    RPL_YOURHOST
                //        "Your host is <servername>, running version <ver>"

                // An example <servername>: cherryh.freenode.net[149.56.134.238/8001]

                match parse_servername(pfx.as_ref(), params) {
                    None => {
                        error!("Could not parse server name in 002 RPL_YOURHOST message.");
                    }
                    Some(servername) => {
                        self.servername = Some(servername);
                    }
                }
            }

            // ERR_NICKNAMEINUSE: Try another nick if we don't have a nick yet.
            Reply { num: 433, .. } | Reply { num: 436, .. } if self.registration.is_some() => {
                if !self.nick_accepted {
                    let new_nick = self.get_next_nick();
                    snd_irc_msg.try_send(wire::nick(new_nick)).unwrap();
                }
            }
            Reply { num: 433, .. } => {
                if !self.nick_accepted {
                    let new_nick = self.get_next_nick();
                    // debug!("new nick: {}", new_nick);
                    snd_ev
                        .try_send(Event::NickChange {
                            new_nick: new_nick.to_owned(),
                        })
                        .unwrap();
                    snd_irc_msg.try_send(wire::nick(new_nick)).unwrap();
                }
            }

            // NICK message sent from the server when our nick change request was successful
            NICK {
                nick: new_nick,
                chans,
            } => {
                match pfx {
                    Some(Pfx::User { nick: old_nick, .. }) | Some(Pfx::Ambiguous(old_nick)) => {
                        if old_nick == &self.current_nick {
                            snd_ev
                                .try_send(Event::NickChange {
                                    new_nick: new_nick.to_owned(),
                                })
                                .unwrap();

                            match utils::find_idx(&self.nicks, |nick| nick == new_nick) {
                                None => {
                                    self.nicks.push(new_nick.to_owned());
                                    self.current_nick_idx = self.nicks.len() - 1;
                                }
                                Some(nick_idx) => {
                                    self.current_nick_idx = nick_idx;
                                }
                            }

                            self.current_nick.clone_from(new_nick);

                            if let Some(ref pwd) = self.nickserv_ident {
                                snd_irc_msg
                                    .try_send(wire::privmsg("NickServ", &format!("identify {pwd}")))
                                    .unwrap();
                            }
                        }

                        // Rename the nick in channel states, also populate the chan list
                        for chan in &mut self.chans {
                            if chan.nicks.remove(old_nick) {
                                chan.nicks.insert(new_nick.to_owned());
                                chans.push(chan.name.to_owned());
                            }
                        }
                    }
                    Some(Pfx::Server(_)) | None => {}
                }
            }

            // RPL_ENDOFMOTD: Join channels, set away status
            Reply { num: 376, .. } if self.registration.is_none() || self.nick_accepted => {
                if self.registration.is_some() {
                    let channels = self.chans.iter().map(|c| c.name.clone()).collect();
                    snd_ev.try_send(Event::AutoJoining(channels)).unwrap();
                }
                if !self.chans.is_empty() {
                    let chans = self.chans.iter().map(|c| c.name.as_ref());
                    snd_irc_msg.try_send(wire::join(chans)).unwrap();
                }
                if self.away_status.is_some() {
                    snd_irc_msg
                        .try_send(wire::away(self.away_status.as_deref()))
                        .unwrap();
                }
            }

            // An explicit PART can also establish absence through Vocal's negative reply.
            Reply {
                num: num @ (403 | 405 | 407 | 437 | 442 | 471 | 473 | 474 | 475 | 476 | 479 | 489),
                params,
            } if params.get(1).is_some_and(|channel| {
                self.chans.iter().any(|chan| {
                    chan.part_pending && chan.name.as_ref() == ChanNameRef::new(channel)
                })
            }) =>
            {
                let channel = ChanNameRef::new(&params[1]);
                if matches!(num, 403 | 442) {
                    self.chans.retain(|chan| chan.name.as_ref() != channel);
                } else if let Some(chan) =
                    self.chans.iter_mut().find(|c| c.name.as_ref() == channel)
                {
                    chan.part_pending = false;
                }
            }

            // A refused automatic rejoin is no longer an active membership.
            Reply {
                num: 403 | 405 | 407 | 437 | 471 | 473 | 474 | 475 | 476 | 479 | 489,
                params,
            } if self.registration.is_some() => {
                if let Some(channel) = params.get(1) {
                    self.chans.retain(|chan| {
                        chan.name.as_ref() != ChanNameRef::new(channel)
                            || matches!(chan.join_state, JoinState::Joined)
                    });
                }
            }

            // RPL_NAMREPLY: Set users in a channel
            Reply { num: 353, params } => {
                let chan = ChanNameRef::new(&params[2]);
                match utils::find_idx(&self.chans, |c| &c.name == chan) {
                    None if self.registration.is_none() => self.chans.push(Chan::with_nicks(
                        chan.to_owned(),
                        params[3]
                            .split_whitespace()
                            .map(|s| wire::drop_nick_prefix(s).to_owned())
                            .collect(),
                    )),
                    None => {}
                    Some(idx) => {
                        let nick_set = &mut self.chans[idx].nicks;
                        for nick in params[3].split_whitespace() {
                            nick_set.insert(wire::drop_nick_prefix(nick).to_owned());
                        }
                    }
                }
            }

            // SASL authentication
            CAP {
                client: _,
                subcommand,
                continuation,
                params,
            } => self.handle_cap(subcommand, *continuation, params, snd_irc_msg),

            // https://ircv3.net/specs/extensions/sasl-3.1.html
            AUTHENTICATE { param } => {
                if param.as_str() == "+" {
                    // Empty AUTHENTICATE response; server accepted the specified SASL mechanism
                    if let Some(ref auth) = self.server_info.sasl_auth {
                        let msg = match auth {
                            SASLAuth::Plain { username, password } => {
                                let msg = format!("{username}\x00{username}\x00{password}");
                                use base64::engine::Engine;
                                base64::engine::general_purpose::STANDARD.encode(msg)
                            }
                            // Reply with an empty response (Empty responses are sent as "AUTHENTICATE +")
                            SASLAuth::External { .. } => "+".to_string(),
                        };
                        snd_irc_msg.try_send(wire::authenticate(&msg)).unwrap();
                    }
                }
            }

            Reply { num: 903, .. } | Reply { num: 904, .. } => {
                // 903: RPL_SASLSUCCESS, 904: ERR_SASLFAIL
                snd_irc_msg.try_send(wire::cap_end()).unwrap();
            }

            // Ignore the rest
            _ => {}
        }
    }
}

const SERVERNAME_PREFIX: &str = "Your host is ";
const SERVERNAME_PREFIX_LEN: usize = SERVERNAME_PREFIX.len();

/// Parse server name from RPL_YOURHOST reply or fallback to using the server name inside
/// Pfx::Server. See https://www.irc.com/dev/docs/refs/numerics/002.html for more info.
pub(super) fn parse_servername(pfx: Option<&Pfx>, params: &[String]) -> Option<String> {
    parse_yourhost_msg(params).or_else(|| parse_server_pfx(pfx))
}

/// Try to parse servername in a 002 RPL_YOURHOST reply params.
fn parse_yourhost_msg(params: &[String]) -> Option<String> {
    let msg = params.get(1).or_else(|| params.get(0))?;
    if msg.len() >= SERVERNAME_PREFIX_LEN && &msg[..SERVERNAME_PREFIX_LEN] == SERVERNAME_PREFIX {
        let slice1 = &msg[SERVERNAME_PREFIX_LEN..];
        let servername_ends = slice1.find('[').or_else(|| slice1.find(','))?;
        Some(slice1[..servername_ends].to_owned())
    } else {
        None
    }
}

/// Get the server name from a prefix.
fn parse_server_pfx(pfx: Option<&Pfx>) -> Option<String> {
    match pfx {
        Some(Pfx::Server(server_name)) | Some(Pfx::Ambiguous(server_name)) => {
            Some(server_name.to_owned())
        }
        Some(Pfx::User { .. }) | None => None,
    }
}
