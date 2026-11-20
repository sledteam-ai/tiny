#![allow(clippy::cognitive_complexity)]
#![allow(clippy::unneeded_field_pattern)]

//! IRC event handling

use crate::ui::UI;
use libtiny_common::{ChanNameRef, MsgTarget, TabStyle};
use libtiny_wire as wire;

use tokio::sync::mpsc;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use std::time::Duration;

const INTENTIONAL_SHUTDOWN_LINGER: Duration = Duration::from_millis(600);
const SLEDTEAM_SHUTDOWN_ERROR: &str = "SLEDTEAM_SHUTDOWN Sledteam runtime is shutting down";

pub(crate) trait Client {
    fn get_serv_name(&self) -> &str;

    fn get_nick(&self) -> String;

    fn is_nick_accepted(&self) -> bool;

    fn join(&self, _chan: &ChanNameRef) {}

    fn sledserv_request_fits(&self, _request: &str) -> bool {
        true
    }
    fn send_sledserv_request(&self, request: &str);
}

impl Client for libtiny_client::Client {
    fn sledserv_request_fits(&self, request: &str) -> bool {
        self.split_privmsg(crate::sledserv::NICK.len(), request)
            .next()
            == Some(request)
    }

    fn send_sledserv_request(&self, request: &str) {
        let mut client = self.clone();
        client.privmsg(crate::sledserv::NICK, request, false);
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

    fn join(&self, chan: &ChanNameRef) {
        let mut client = (*self).clone();
        libtiny_client::Client::join(&mut client, std::iter::once(chan));
    }
}

pub(crate) async fn task(
    rcv_ev: mpsc::Receiver<libtiny_client::Event>,
    ui: UI,
    client: Box<dyn Client>,
) {
    task_with_linger(rcv_ev, ui, client, INTENTIONAL_SHUTDOWN_LINGER).await;
}

pub(crate) async fn task_with_linger(
    rcv_ev: mpsc::Receiver<libtiny_client::Event>,
    ui: UI,
    client: Box<dyn Client>,
    intentional_shutdown_linger: Duration,
) {
    let _connection_lifetime =
        crate::sledserv::ConnectionLifetime::begin(&ui, client.get_serv_name());
    let mut rcv_ev = ReceiverStream::new(rcv_ev);
    while let Some(ev) = rcv_ev.next().await {
        if !_connection_lifetime.is_current() {
            return;
        }
        if handle_conn_ev(&ui, &*client, ev) {
            // Let the application-wide quit event send the sole Client::quit command. Sending it
            // through this client clone first would close the command receiver before that event.
            tokio::time::sleep(intentional_shutdown_linger).await;
            ui.clear_terminal_on_exit();
            ui.quit(None);
            return;
        }
        ui.draw();
    }
}

pub(crate) fn handle_conn_ev(ui: &UI, client: &dyn Client, ev: libtiny_client::Event) -> bool {
    crate::joins::observe_event(ui, client, &ev);
    use libtiny_client::Event::*;
    match ev {
        ResolvingHost => {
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
                time::now(),
                &MsgTarget::AllServTabs { serv },
            );
            ui.clear_nicks(serv);
        }
        IoErr(err) => {
            ui.add_err_msg(
                &format!("Connection error: {err}"),
                time::now(),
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
                time::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        TlsErr(err) => {
            ui.add_err_msg(
                &format!("TLS error: {err}"),
                time::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
            );
        }
        CantResolveAddr => {
            ui.add_err_msg(
                "Can't resolve address",
                time::now(),
                &MsgTarget::AllServTabs {
                    serv: client.get_serv_name(),
                },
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
        WireError(err) => {
            ui.add_err_msg(
                &format!("Wire protocol error: {err}"),
                time::now(),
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

    let wire::Msg { pfx, cmd, .. } = msg;
    let ts = time::now();
    let serv = client.get_serv_name();
    match cmd {
        PRIVMSG {
            target,
            msg,
            is_notice,
            ctcp,
        } => {
            let pfx = match pfx {
                Some(pfx) => pfx,
                None => {
                    debug!("PRIVMSG without prefix: {msg:?}");
                    return;
                }
            };

            // Sender to be shown in the UI
            let sender = match pfx {
                Server(ref serv) => serv,
                User { ref nick, .. } | Ambiguous(ref nick) => nick,
            };

            if sender.eq_ignore_ascii_case(crate::sledserv::NICK)
                && matches!(target, wire::MsgTarget::User(ref target) if target == &client.get_nick())
                && !is_notice
                && ctcp.is_none()
            {
                if let Some(reply) = ui.consume_sledserv_reply(serv, sender, &msg) {
                    crate::sledserv::apply_reply(client, ui, serv, reply);
                    return;
                }
            }

            if ctcp == Some(wire::CTCP::Version) {
                let msg_target = if ui.user_tab_exists(serv, sender) {
                    MsgTarget::User { serv, nick: sender }
                } else {
                    MsgTarget::Server { serv }
                };
                ui.add_client_msg(
                    &format!("Received version request from {sender}"),
                    &msg_target,
                );
                return;
            }

            let is_action = ctcp == Some(wire::CTCP::Action);

            match target {
                wire::MsgTarget::Chan(chan) => {
                    let ui_msg_target = MsgTarget::Chan { serv, chan: &chan };
                    // Highlight the message if it mentions us.
                    if mentions_user(&msg, &client.get_nick()) {
                        add_privmsg(
                            ui,
                            sender,
                            &msg,
                            ts,
                            &ui_msg_target,
                            true,
                            is_action,
                            is_multiline,
                        );
                        ui.set_tab_style(TabStyle::Highlight, &ui_msg_target);
                        let mentions_target = MsgTarget::Server { serv: "mentions" };
                        ui.add_msg(
                            &format!(
                                "{} in {}:{}: {}",
                                sender,
                                serv,
                                ui.display_channel(&chan),
                                msg
                            ),
                            ts,
                            &mentions_target,
                        );
                        ui.set_tab_style(TabStyle::Highlight, &mentions_target);
                    } else {
                        add_privmsg(
                            ui,
                            sender,
                            &msg,
                            ts,
                            &ui_msg_target,
                            false,
                            is_action,
                            is_multiline,
                        );
                        ui.set_tab_style(TabStyle::NewMsg, &ui_msg_target);
                    }
                }
                wire::MsgTarget::User(target) => {
                    // If the sender is a server we show the message in the server tab. Otherwise
                    // we show it in a private tab.
                    //
                    // Some bouncers send PRIVMSGs from users with ambiguous prefix without a
                    // `user@host` part so we treat ambiguity as nick. See #247.
                    match pfx {
                        Server(_) => {
                            let msg_target = MsgTarget::Server { serv };
                            add_privmsg(
                                ui,
                                serv,
                                &msg,
                                ts,
                                &msg_target,
                                false,
                                is_action,
                                is_multiline,
                            );
                            if target == client.get_nick() {
                                ui.set_tab_style(TabStyle::Highlight, &msg_target);
                            } else {
                                ui.set_tab_style(TabStyle::NewMsg, &msg_target);
                            }
                        }
                        User { ref nick, .. } | Ambiguous(ref nick) => {
                            if target == client.get_nick() {
                                // Message is sent to us. Show NOTICE messages in server tabs if we
                                // don't have a tab for the sender already (see #21).
                                let msg_target = if is_notice && !ui.user_tab_exists(serv, nick) {
                                    MsgTarget::Server { serv }
                                } else {
                                    MsgTarget::User { serv, nick }
                                };
                                add_privmsg(
                                    ui,
                                    nick,
                                    &msg,
                                    ts,
                                    &msg_target,
                                    false,
                                    is_action,
                                    is_multiline,
                                );
                                ui.set_tab_style(TabStyle::Highlight, &msg_target);
                            } else {
                                // PRIVMSG not sent to us. This case can happen in a few cases:
                                //
                                // - When using a bouncer, see #271. When multiple clients connect
                                //   to the same bouncer and one of them sends a PRIVMSG, the
                                //   message is relayed to the other clients. Example:
                                //
                                //       <our_nick> PRIVMSG <target> :...
                                //
                                //   In this case (when the sender is us) we show the message in
                                //   the target's tab and our nick as the sender.
                                //
                                // - When the message target is a "host mask" (e.g. message was
                                //   sent to all users matching a mask), see #278. Example:
                                //
                                //       <some prefix> PRIVMSG $$* :...
                                //
                                //    In this case (when the sender is not us) we show the message
                                //    in the target's tab as the prefix as the sender.

                                match pfx {
                                    Server(ref sender) => {
                                        // A message sent by a server to someone other than us?
                                        // The target is probably a host mask. Show the message in
                                        // the server tab.
                                        let msg_target = MsgTarget::Server { serv };
                                        add_privmsg(
                                            ui,
                                            sender,
                                            &msg,
                                            ts,
                                            &msg_target,
                                            false,
                                            is_action,
                                            is_multiline,
                                        );
                                        ui.set_tab_style(TabStyle::Highlight, &msg_target);
                                    }
                                    User { ref nick, .. } | Ambiguous(ref nick) => {
                                        if nick == &client.get_nick() {
                                            // Case (1). Don't highlight the tab as `Highlight`:
                                            // the message was sent by us so the tab probably
                                            // doesn't need that much attention. Highlight as
                                            // `NewMsg` instead.
                                            let msg_target = MsgTarget::User {
                                                serv,
                                                nick: &target,
                                            };
                                            add_privmsg(
                                                ui,
                                                &client.get_nick(),
                                                &msg,
                                                ts,
                                                &msg_target,
                                                false,
                                                is_action,
                                                is_multiline,
                                            );
                                            // Don't highlight the tab as `Highlight`: the message was sent by us so
                                            // the tab probably doesn't need that much attention. Highlight as `NewMsg`
                                            // instead.
                                            ui.set_tab_style(TabStyle::NewMsg, &msg_target);
                                        } else {
                                            // Case (2)
                                            let msg_target = MsgTarget::User { serv, nick };
                                            add_privmsg(
                                                ui,
                                                nick,
                                                &msg,
                                                ts,
                                                &msg_target,
                                                false,
                                                is_action,
                                                is_multiline,
                                            );
                                            ui.set_tab_style(TabStyle::Highlight, &msg_target);
                                        }
                                    }
                                };
                            }
                        }
                    }
                }
            }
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
                if ui.take_initial_camp_hint(&chan) {
                    crate::cmd::sledteam::send_request(
                        ui,
                        client,
                        libtiny_common::MsgSource::Chan {
                            serv: serv.to_owned(),
                            chan: chan.clone(),
                        },
                        "hint",
                        false,
                    );
                }
            } else {
                let nick = wire::drop_nick_prefix(&nick);
                let ts = Some(time::now());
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
                    Some(time::now()),
                    &MsgTarget::Chan { serv, chan: &chan },
                );
                ui.set_tab_style(TabStyle::JoinOrPart, &MsgTarget::Chan { serv, chan: &chan })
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
                ui.remove_nick(nick, Some(time::now()), &MsgTarget::Chan { serv, chan });
            }
            if ui.user_tab_exists(serv, nick) {
                ui.remove_nick(nick, Some(time::now()), &MsgTarget::User { serv, nick });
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
                    time::now(),
                    &MsgTarget::Chan { serv, chan },
                );
            }
            if ui.user_tab_exists(serv, &old_nick) {
                ui.rename_nick(
                    &old_nick,
                    &nick,
                    time::now(),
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
                    time::now(),
                    &MsgTarget::AllServTabs { serv },
                );
            }
        }

        PING { .. } | PONG { .. } => {
            // Ignore
        }

        ERROR { msg } => {
            if msg == SLEDTEAM_SHUTDOWN_ERROR {
                ui.mark_intentional_shutdown(serv);
            }
            ui.add_err_msg(&msg, time::now(), &MsgTarget::AllServTabs { serv });
        }

        TOPIC { chan, topic } => {
            ui.set_topic(&topic, time::now(), serv, &chan);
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
                        time::now(),
                        &msg_target,
                    );
                }
            }
            "LS" => {
                if !params.iter().any(|cap| cap.as_str() == "sasl") {
                    let msg_target = MsgTarget::Server { serv };
                    ui.add_err_msg(
                        "Server does not support SASL authentication",
                        time::now(),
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
                ui.add_msg(msg, time::now(), &MsgTarget::Server { serv });
            } else if n == 4 // RPL_MYINFO
                    || n == 5 // RPL_BOUNCE
                    || (252..=254).contains(&n)
            // RPL_LUSEROP, RPL_LUSERUNKNOWN, RPL_LUSERCHANNELS
            {
                let msg = params.into_iter().collect::<Vec<String>>().join(" ");
                ui.add_msg(&msg, time::now(), &MsgTarget::Server { serv });
            } else if (n == 265 || n == 266 || n == 250) && n_params > 0 {
                let msg = &params[n_params - 1];
                ui.add_msg(msg, time::now(), &MsgTarget::Server { serv });
            }
            // RPL_TOPIC
            else if n == 332 && (n_params == 3 || n_params == 2) {
                // RFC 2812 says this will have 2 arguments, but freenode sends 3 arguments (extra
                // one being our nick).
                let chan = &params[n_params - 2];
                let topic = &params[n_params - 1];
                ui.set_topic(topic, time::now(), serv, ChanNameRef::new(chan));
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
                    &format!("{nick} is away: {msg}"),
                    &MsgTarget::User { serv, nick },
                );
            } else {
                match pfx {
                    Some(Server(msg_serv)) | Some(Ambiguous(msg_serv)) => {
                        let msg_target = MsgTarget::Server { serv };
                        ui.add_privmsg(
                            &msg_serv,
                            &params.join(" "),
                            time::now(),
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
                    time::now(),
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

#[allow(clippy::too_many_arguments)]
fn add_privmsg(
    ui: &UI,
    sender: &str,
    msg: &str,
    ts: time::Tm,
    target: &MsgTarget,
    highlight: bool,
    is_action: bool,
    is_multiline: bool,
) {
    if is_multiline && !is_action {
        let lines = msg.split('\n').map(str::to_owned).collect::<Vec<_>>();
        ui.add_multiline_privmsg(sender, &lines, ts, target, highlight);
    } else {
        ui.add_privmsg(sender, msg, ts, target, highlight, is_action);
    }
}

/// Whether `msg` mentions `nick`.
///
/// This takes IRC nick syntax into account (following [1]) when checking match boundaries, to
/// avoid generating highlights incorrectly. For example, if the nick is "abc" and the messsage is
/// "abcd" we don't consider that a mention, but we consider it a mention in message "abc: hi".
///
/// [1]: https://modern.ircdocs.horse/#clients
fn mentions_user(msg: &str, nick: &str) -> bool {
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

#[test]
fn intentional_shutdown_uses_brief_linger() {
    assert_eq!(INTENTIONAL_SHUTDOWN_LINGER, Duration::from_millis(600));
}
