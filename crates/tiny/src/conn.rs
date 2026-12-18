#![allow(clippy::cognitive_complexity)]
#![allow(clippy::unneeded_field_pattern)]

//! IRC event handling

use crate::ui::UI;
use libtiny_common::{ChanNameRef, MsgTarget, TabStyle, clock};
use libtiny_wire as wire;

const SLEDTEAM_SHUTDOWN_ERROR: &str = "SLEDTEAM_SHUTDOWN Sledteam runtime is shutting down";

pub(crate) trait Client {
    fn get_serv_name(&self) -> &str;

    fn get_nick(&self) -> String;

    fn is_nick_accepted(&self) -> bool;

    fn receives_multiline(&self) -> bool {
        true
    }

    fn join(&self, _chan: &ChanNameRef) -> bool {
        false
    }

    fn request_history(&self, _chan: &ChanNameRef, _request: u64, _before: Option<&str>) -> bool {
        false
    }

    fn sledserv_request_fits(&self, _request: &str, _origin: Option<&str>) -> bool {
        true
    }
    fn send_sledserv_request(&self, request: &str, _origin: Option<&str>);
}

impl Client for libtiny_client::Client {
    fn request_history(&self, chan: &ChanNameRef, request: u64, before: Option<&str>) -> bool {
        self.request_history(chan, request, before)
    }

    fn sledserv_request_fits(&self, request: &str, origin: Option<&str>) -> bool {
        if let Some(origin) = origin {
            return crate::cmd::sledteam::tagged_request_frame(request, origin).is_some();
        }
        self.split_privmsg(crate::sledserv::NICK.len(), request)
            .next()
            == Some(request)
    }

    fn send_sledserv_request(&self, request: &str, origin: Option<&str>) {
        let mut client = self.clone();
        if let Some(origin) = origin {
            let frame = crate::cmd::sledteam::tagged_request_frame(request, origin)
                .expect("tagged SledServ request checked before recording");
            client.raw_msg(&frame);
        } else {
            client.privmsg(crate::sledserv::NICK, request, false);
        }
    }

    fn get_serv_name(&self) -> &str {
        self.get_serv_name()
    }

    fn get_nick(&self) -> String {
        self.get_nick()
    }

    fn is_nick_accepted(&self) -> bool {
        self.is_nick_accepted()
    }

    fn receives_multiline(&self) -> bool {
        self.receives_multiline()
    }

    fn join(&self, chan: &ChanNameRef) -> bool {
        self.try_join(std::iter::once(chan))
    }
}

pub(crate) use crate::conn_task::task;
#[cfg(test)]
pub(crate) use crate::conn_task::task_with_linger;

pub(crate) fn handle_conn_ev(ui: &UI, client: &dyn Client, ev: libtiny_client::Event) -> bool {
    crate::joins::observe_event(ui, client, &ev);
    use libtiny_client::Event::*;
    match ev {
        ResolvingHost => {
            ui.clear_sledserv_requests(client.get_serv_name());
            ui.add_client_msg(
                "Resolving host...",
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        Connecting(sock_addr) => {
            ui.add_client_msg(
                &format!("Connecting to {sock_addr}"),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        AutoJoining(_) => {}
        Connected => {
            ui.add_client_msg(
                "Connected.",
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        Disconnected => {
            ui.clear_sledserv_requests(client.get_serv_name());
            let serv = client.get_serv_name();
            ui.add_err_msg(
                &format!(
                    "Disconnected. Will try to reconnect in {} seconds.",
                    libtiny_client::RECONNECT_SECS
                ),
                clock::now(),
                &MsgTarget::AllServTabs { serv },
            );
            ui.clear_nicks(serv);
        }
        IoErr(err) => {
            ui.add_err_msg(
                &format!("Connection error: {err}"),
                clock::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        ConnectionClosed => {
            ui.clear_sledserv_requests(client.get_serv_name());
            if ui.take_intentional_shutdown(client.get_serv_name()) {
                return true;
            }
            ui.add_err_msg(
                "Connection closed on the remote end",
                clock::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        TlsErr(err) => {
            ui.add_err_msg(
                &format!("TLS error: {err}"),
                clock::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        CantResolveAddr => {
            ui.add_err_msg(
                "Can't resolve address",
                clock::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        RegistrationFailed(reason) => {
            let serv = client.get_serv_name();
            ui.clear_sledserv_requests(serv);
            ui.clear_nicks(serv);
            ui.add_err_msg(
                &format!("Registration failed: {reason} Use /connect to retry."),
                clock::now(),
                &MsgTarget::AllServTabs { serv },
            );
        }
        NickChange { new_nick } => {
            ui.set_nick(client.get_serv_name(), &new_nick);
        }
        Msg(msg) => {
            handle_irc_msg(ui, client, msg, false);
        }
        MultilineMsg(msg) => {
            handle_irc_msg(ui, client, msg, true);
        }
        History(page) => crate::history::display(ui, client.get_serv_name(), page),
        HistoryFailed { channel, request } => {
            ui.history_failed(client.get_serv_name(), &channel, request)
        }
        WireError(err) => {
            ui.add_err_msg(
                &format!("Wire protocol error: {err}"),
                clock::now(),
                &MsgTarget::Server {
                    serv: client.get_serv_name(),
                },
            );
        }
        ChannelJoinError { chan, msg } => ui.add_client_msg(
            &msg,
            &MsgTarget::Chan {
                serv: client.get_serv_name(),
                chan: &chan,
            },
        ),
    }
    false
}

fn handle_irc_msg(ui: &UI, client: &dyn Client, msg: wire::Msg, is_multiline: bool) {
    use wire::Cmd::*;
    use wire::Pfx::*;

    let wire::Msg { pfx, cmd, tags } = msg;
    let serv = client.get_serv_name();
    match cmd {
        PRIVMSG {
            target,
            msg,
            is_notice,
            ctcp,
        } => {
            let tag = |name| {
                tags.iter()
                    .find(|tag| tag.key == name)
                    .and_then(|tag| tag.value.as_deref())
            };
            crate::irc_chat::show(
                ui,
                client,
                pfx,
                target,
                &msg,
                is_notice,
                ctcp,
                is_multiline,
                tag("msgid"),
                tag("time"),
                tag("sledteam/role"),
            );
        }

        JOIN { chan } => {
            let nick = match pfx {
                Some(User { nick, .. }) | Some(Ambiguous(nick)) => nick,
                Some(Server(_)) | None => {
                    debug!(
                        "JOIN with weird prefix: pfx={:?}, cmd={:?}",
                        pfx,
                        JOIN { chan }
                    );
                    return;
                }
            };

            if nick == client.get_nick() {
                crate::joins::own_join(ui, serv, &chan);
                if let Some(source) = ui
                    .current_tab()
                    .filter(|source| source.chan_name() == Some(&*chan))
                {
                    crate::sledserv::catalogue::request(ui, client, &source);
                }
            } else {
                let nick = wire::drop_nick_prefix(&nick);
                let ts = Some(clock::now());
                ui.add_nick(nick, ts, &MsgTarget::Chan { serv, chan: &chan });
                // Also update the private message tab if it exists
                // Nothing will be shown if the user already known to be online by the tab
                if ui.user_tab_exists(serv, nick) {
                    ui.add_nick(nick, ts, &MsgTarget::User { serv, nick });
                }
                ui.set_tab_style(TabStyle::JoinOrPart, &MsgTarget::Chan { serv, chan: &chan })
            }
        }

        PART { chan, msg } => {
            let nick = match pfx {
                Some(User { nick, .. }) | Some(Ambiguous(nick)) => nick,
                Some(Server(_)) | None => {
                    debug!(
                        "PART with weird prefix: pfx={:?}, cmd={:?}",
                        pfx,
                        PART { chan, msg }
                    );
                    return;
                }
            };
            if nick != client.get_nick() {
                ui.remove_nick(
                    &nick,
                    Some(clock::now()),
                    &MsgTarget::Chan { serv, chan: &chan },
                );
                ui.set_tab_style(TabStyle::JoinOrPart, &MsgTarget::Chan { serv, chan: &chan })
            } else if ui.is_managed_server(serv)
                && let Some(reason) = msg
            {
                ui.add_client_msg(&reason, &MsgTarget::Chan { serv, chan: &chan });
            }
        }

        QUIT { chans, msg } => {
            let nick = match pfx {
                Some(User { ref nick, .. }) | Some(Ambiguous(ref nick)) => nick,
                Some(Server(_)) | None => {
                    debug!(
                        "QUIT with weird prefix: pfx={:?}, cmd={:?}",
                        pfx,
                        QUIT { chans, msg }
                    );
                    return;
                }
            };

            for chan in &chans {
                ui.remove_nick(nick, Some(clock::now()), &MsgTarget::Chan { serv, chan });
            }
            if ui.user_tab_exists(serv, nick) {
                ui.remove_nick(nick, Some(clock::now()), &MsgTarget::User { serv, nick });
            }
        }

        NICK { nick, chans } => {
            let old_nick = match pfx {
                Some(User { nick, .. }) | Some(Ambiguous(nick)) => nick,
                Some(Server(_)) | None => {
                    debug!(
                        "NICK with weird prefix: pfx={:?}, cmd={:?}",
                        pfx,
                        NICK { nick, chans }
                    );
                    return;
                }
            };

            for chan in &chans {
                ui.rename_nick(
                    &old_nick,
                    &nick,
                    clock::now(),
                    &MsgTarget::Chan { serv, chan },
                );
            }
            if ui.user_tab_exists(serv, &old_nick) {
                ui.rename_nick(
                    &old_nick,
                    &nick,
                    clock::now(),
                    &MsgTarget::User {
                        serv,
                        nick: &old_nick,
                    },
                );
            }
        }

        Reply { num: 433, .. } => {
            // ERR_NICKNAMEINUSE. If the nick is accepted once then the error is for a nick change
            // request from the user, so show an error message. Otherwise don't show an error
            // message, the client will be silently searching for an available nick.
            if client.is_nick_accepted() {
                ui.add_err_msg(
                    "Nickname is already in use",
                    clock::now(),
                    &MsgTarget::AllServTabs { serv },
                );
            }
        }

        PING { .. } | PONG { .. } => {
            // Ignore
        }

        ERROR { msg } => {
            ui.clear_sledserv_requests(serv);
            if msg == SLEDTEAM_SHUTDOWN_ERROR {
                ui.mark_intentional_shutdown(serv);
            }
            ui.add_err_msg(&msg, clock::now(), &MsgTarget::AllServTabs { serv });
        }

        TOPIC { chan, topic } => {
            ui.set_topic(&topic, clock::now(), serv, &chan);
        }

        CAP {
            client: _,
            subcommand,
            continuation: _,
            params,
        } => match subcommand.as_ref() {
            "NAK" => {
                if params.iter().any(|cap| cap.as_str() == "sasl") {
                    let msg_target = MsgTarget::Server { serv };
                    ui.add_err_msg(
                        "Server rejected using SASL authentication capability",
                        clock::now(),
                        &msg_target,
                    );
                }
            }
            "LS" => {
                if !ui.is_managed_server(serv) && !params.iter().any(|cap| cap.as_str() == "sasl") {
                    let msg_target = MsgTarget::Server { serv };
                    ui.add_err_msg(
                        "Server does not support SASL authentication",
                        clock::now(),
                        &msg_target,
                    );
                }
            }
            "ACK" => {}
            cmd => {
                debug!("Ignoring CAP subcommand {cmd}: params={params:?}");
            }
        },

        AUTHENTICATE { .. } => {
            // Ignore
        }

        Reply { num: n, params } => {
            let n_params = params.len();
            if n == 471 && n_params >= 3 && ui.is_managed_server(serv) {
                let channel = ChanNameRef::new(&params[1]);
                let target = if ui
                    .current_tab()
                    .is_some_and(|source| source.serv_name() == serv)
                {
                    MsgTarget::CurrentTab
                } else {
                    MsgTarget::Server { serv }
                };
                ui.add_client_err_msg(
                    &format!(
                        "Could not join {}: {}",
                        ui.display_channel(serv, channel),
                        params[2]
                    ),
                    &target,
                );
                return;
            }
            if (
                n <= 003 // RPL_WELCOME, RPL_YOURHOST, RPL_CREATED
                    || n == 251 // RPL_LUSERCLIENT
                    || n == 255 // RPL_LUSERME
                    || n == 372 // RPL_MOTD
                    || n == 375 // RPL_MOTDSTART
                    || n == 376
                // RPL_ENDOFMOTD
            ) && n_params == 2
            {
                let msg = &params[1];
                ui.add_msg(msg, clock::now(), &MsgTarget::Server { serv });
            } else if n == 4 // RPL_MYINFO
                    || n == 5 // RPL_BOUNCE
                    || (252..=254).contains(&n)
            // RPL_LUSEROP, RPL_LUSERUNKNOWN, RPL_LUSERCHANNELS
            {
                let msg = params.into_iter().collect::<Vec<String>>().join(" ");
                ui.add_msg(&msg, clock::now(), &MsgTarget::Server { serv });
            } else if (n == 265 || n == 266 || n == 250) && n_params > 0 {
                let msg = &params[n_params - 1];
                ui.add_msg(msg, clock::now(), &MsgTarget::Server { serv });
            }
            // RPL_TOPIC
            else if n == 332 && (n_params == 3 || n_params == 2) {
                // RFC 2812 says this will have 2 arguments, but freenode sends 3 arguments (extra
                // one being our nick).
                let chan = &params[n_params - 2];
                let topic = &params[n_params - 1];
                ui.set_topic(topic, clock::now(), serv, ChanNameRef::new(chan));
            }
            // RPL_NAMREPLY: List of users in a channel
            else if n == 353 && n_params > 3 {
                let chan = &params[2];
                let chan_target = MsgTarget::Chan {
                    serv,
                    chan: ChanNameRef::new(chan),
                };

                for nick in params[3].split_whitespace() {
                    ui.add_nick(wire::drop_nick_prefix(nick), None, &chan_target);
                }
            }
            // RPL_ENDOFNAMES: End of NAMES list
            else if n == 366 {
            }
            // RPL_UNAWAY or RPL_NOWAWAY
            else if (n == 305 || n == 306) && n_params > 1 {
                let msg = &params[1];
                ui.add_client_msg(msg, &MsgTarget::AllServTabs { serv });
            }
            // ERR_NOSUCHNICK
            else if n == 401 && n_params > 2 {
                let nick = &params[1];
                let msg = &params[2];
                ui.add_client_msg(msg, &MsgTarget::User { serv, nick });
            // RPL_AWAY
            } else if n == 301 && n_params > 2 {
                let nick = &params[1];
                let msg = &params[2];
                ui.add_client_msg(
                    &format!("{} is away: {msg}", ui.participant_name(serv, nick)),
                    &MsgTarget::User { serv, nick },
                );
            } else {
                match pfx {
                    Some(Server(msg_serv)) | Some(Ambiguous(msg_serv)) => {
                        let msg_target = MsgTarget::Server { serv };
                        ui.add_privmsg(
                            &msg_serv,
                            &params.join(" "),
                            clock::now(),
                            &msg_target,
                            false,
                            false,
                        );
                        ui.set_tab_style(TabStyle::NewMsg, &msg_target);
                    }
                    Some(User { .. }) | None => {
                        debug!("Ignoring numeric reply {n}: pfx={pfx:?}, params={params:?}");
                    }
                }
            }
        }

        BATCH { .. } => {}

        Other { cmd, params } => match pfx {
            Some(Server(msg_serv)) => {
                let msg_target = MsgTarget::Server { serv };
                ui.add_privmsg(
                    &msg_serv,
                    &params.join(" "),
                    clock::now(),
                    &msg_target,
                    false,
                    false,
                );
                ui.set_tab_style(TabStyle::NewMsg, &msg_target);
            }
            Some(User { .. }) | Some(Ambiguous(_)) | None => {
                debug!("Ignoring command {cmd}: pfx={pfx:?}, params={params:?}");
            }
        },
    }
}

/// Whether `msg` mentions `nick`.
///
/// This takes IRC nick syntax into account (following [1]) when checking match boundaries, to
/// avoid generating highlights incorrectly. For example, if the nick is "abc" and the messsage is
/// "abcd" we don't consider that a mention, but we consider it a mention in message "abc: hi".
///
/// [1]: https://modern.ircdocs.horse/#clients
pub(crate) fn mentions_user(msg: &str, nick: &str) -> bool {
    for (match_idx, _) in msg.match_indices(nick) {
        if check_nick_left_boundary(msg, match_idx)
            && check_nick_right_boundary(msg, match_idx + nick.len())
        {
            return true;
        }
    }

    false
}

fn check_nick_left_boundary(msg: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }

    matches!(
        msg.as_bytes()[idx - 1],
        b' ' | b',' | b'*' | b'?' | b'!' | b'@' | b'.' | b'&' | b':' | b'#' | b'+' | b'~'
    )
}

fn check_nick_right_boundary(msg: &str, idx: usize) -> bool {
    matches!(
        msg.as_bytes().get(idx),
        None | Some(b' ' | b',' | b'*' | b'?' | b'!' | b'@' | b'.' | b':')
    )
}

#[test]
fn mention_check() {
    assert!(!mentions_user("", "abc"));
    assert!(mentions_user("abc", "abc"));
    assert!(mentions_user("abc: hi", "abc"));
    assert!(mentions_user(" abc", "abc"));
    assert!(mentions_user(" abc,", "abc"));
    assert!(!mentions_user(" aaaa ", "aa"));
    assert!(mentions_user(" aa,aa ", "aa"));
}
