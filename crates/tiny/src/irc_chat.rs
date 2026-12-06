//! Present conversational IRC events with separate connection addresses and speaker labels.

use std::borrow::Cow;

use libtiny_common::{MsgTarget, TabStyle, clock};
use libtiny_wire::{self as wire, CTCP, Pfx};
use time::OffsetDateTime;

use crate::conn::{Client, mentions_user};
use crate::ui::UI;

#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    ui: &UI,
    client: &dyn Client,
    prefix: Option<Pfx>,
    target: wire::MsgTarget,
    msg: &str,
    is_notice: bool,
    ctcp: Option<CTCP>,
    is_multiline: bool,
    msgid: Option<&str>,
    server_time: Option<&str>,
    role: Option<&str>,
) {
    let Some(prefix) = prefix else {
        debug!("PRIVMSG without prefix: {msg:?}");
        return;
    };
    let serv = client.get_serv_name();
    let nick = client.get_nick();
    let sender = match &prefix {
        Pfx::Server(server) => server,
        Pfx::User { nick, .. } | Pfx::Ambiguous(nick) => nick,
    };
    let trace_bop = msg == "bop" && !is_notice;
    if trace_bop {
        trace_first_run_reply(format_args!(
            "reply_received sender={sender} target={target:?} msgid={msgid:?}"
        ));
    }
    let own = !matches!(prefix, Pfx::Server(_)) && sender.eq_ignore_ascii_case(&nick);
    let managed = ui.is_managed_server(serv);
    if managed
        && is_notice
        && ctcp.is_none()
        && !is_multiline
        && let wire::MsgTarget::Chan(chan) = &target
    {
        if ui.joins.is_joined(serv, chan) {
            let target = MsgTarget::Chan { serv, chan };
            ui.add_client_notify_msg(msg, &target);
            ui.set_tab_style(TabStyle::NewMsg, &target);
        }
        return;
    }
    if let wire::MsgTarget::User(target) = &target {
        let sledserv = sender.eq_ignore_ascii_case(crate::sledserv::NICK);
        if managed && sledserv && !target.eq_ignore_ascii_case(&nick) {
            return;
        }
        if sledserv
            && target.eq_ignore_ascii_case(&nick)
            && !is_notice
            && ctcp.is_none()
            && let Some(reply) = ui.consume_sledserv_reply(serv, sender, msg)
        {
            crate::sledserv::apply_reply(client, ui, serv, reply);
            return;
        }
        if own
            && target.eq_ignore_ascii_case(crate::sledserv::NICK)
            && ui.is_sledserv_request_echo(serv, msg)
        {
            return;
        }
    }

    if ctcp == Some(CTCP::Version) {
        if !own {
            let target = if ui.user_tab_exists(serv, sender) {
                MsgTarget::User { serv, nick: sender }
            } else {
                MsgTarget::Server { serv }
            };
            ui.add_client_msg(&format!("Received version request from {sender}"), &target);
        }
        return;
    }

    // Vocal repeats the same ID on consecutive fallback fragments when the
    // recipient lacks multiline. Keep the body lines under the first sender row.
    let fallback_id = msgid.filter(|id| {
        managed
            && !is_multiline
            && ctcp.is_none()
            && !client.receives_multiline()
            && crate::sledteam_session::is_canonical_ulid(id)
    });
    let ts = server_time
        .filter(|_| managed)
        .and_then(crate::history::server_time)
        .unwrap_or_else(|| timestamp(msgid, managed));
    if let wire::MsgTarget::Chan(chan) = &target
        && ui.is_terrain(serv, chan)
        && let Some(id) = msgid.filter(|id| crate::sledteam_session::is_canonical_ulid(id))
        && ui.has_channel_message(serv, chan, id)
    {
        if let Some(id) = fallback_id {
            ui.append_message_line(&MsgTarget::Chan { serv, chan }, id, msg, sender, ts);
        }
        if trace_bop {
            trace_first_run_reply(format_args!("reply_already_present msgid={id}"));
        }
        return;
    }

    let label = ui.conversation_label(serv, sender, role, own);
    let mut text = Cow::Borrowed(msg);
    let (target, sender, highlight, style) = match &target {
        wire::MsgTarget::Chan(chan) => {
            let mentioned = !own
                && if ui.is_managed_server(serv) {
                    mentions_user(&msg.to_ascii_lowercase(), &nick.to_ascii_lowercase())
                } else {
                    mentions_user(msg, &nick)
                };
            if mentioned {
                let mentions = MsgTarget::Server { serv: "mentions" };
                ui.add_mention(
                    &format!(
                        "{} in {}:{}: {}",
                        label,
                        serv,
                        ui.display_channel(serv, chan),
                        msg
                    ),
                    ts,
                    &mentions,
                    ui.is_terrain(serv, chan),
                );
                ui.set_tab_style(TabStyle::Highlight, &mentions);
            }
            if own && ctcp.is_none() {
                text = display_address(ui, serv, msg);
            }
            (
                MsgTarget::Chan { serv, chan },
                sender.as_str(),
                mentioned,
                if mentioned {
                    TabStyle::Highlight
                } else {
                    TabStyle::NewMsg
                },
            )
        }
        wire::MsgTarget::User(target) => {
            let addressed_to_us = target.eq_ignore_ascii_case(&nick);
            let (target, sender) = if matches!(prefix, Pfx::Server(_)) {
                (MsgTarget::Server { serv }, serv)
            } else if own {
                (outgoing_user_target(serv, target), sender.as_str())
            } else if addressed_to_us && is_notice && !ui.user_tab_exists(serv, sender) {
                (MsgTarget::Server { serv }, sender.as_str())
            } else {
                (MsgTarget::User { serv, nick: sender }, sender.as_str())
            };
            let style = if own || matches!(prefix, Pfx::Server(_)) && !addressed_to_us {
                TabStyle::NewMsg
            } else {
                TabStyle::Highlight
            };
            (target, sender, false, style)
        }
    };

    let label = if matches!(prefix, Pfx::Server(_)) {
        sender
    } else {
        label
    };
    if let Some(id) = fallback_id
        && ui.append_message_line(&target, id, msg, sender, ts)
    {
        return;
    }
    let speaker_color = if !is_notice && !matches!(target, MsgTarget::Server { .. }) {
        ui.speaker_color(serv, sender, role, own)
    } else {
        None
    };
    let is_action = ctcp == Some(CTCP::Action);
    if is_multiline && !is_action {
        let lines = text.split('\n').map(str::to_owned).collect::<Vec<_>>();
        ui.add_multiline_privmsg(
            sender,
            &lines,
            ts,
            &target,
            highlight,
            msgid,
            Some(label),
            speaker_color,
        );
    } else {
        ui.add_conversation(
            sender,
            &text,
            ts,
            &target,
            highlight,
            is_action,
            msgid,
            Some(label),
            speaker_color,
        );
    }
    ui.set_tab_style(style, &target);
    if trace_bop {
        trace_first_run_reply(format_args!("reply_added msgid={msgid:?}"));
    }
}

pub(crate) fn outgoing_user_target<'a>(serv: &'a str, nick: &'a str) -> MsgTarget<'a> {
    if ["nickserv", "chanserv"]
        .iter()
        .any(|service| nick.eq_ignore_ascii_case(service))
    {
        MsgTarget::Server { serv }
    } else {
        MsgTarget::User { serv, nick }
    }
}

pub(crate) fn display_address<'a>(ui: &UI, serv: &str, text: &'a str) -> Cow<'a, str> {
    let first_line = text.split('\n').next().unwrap_or_default();
    let indentation = first_line.len() - first_line.trim_start().len();
    let trimmed = &text[indentation..];
    let Some((address, rest)) = trimmed.split_once(':') else {
        return Cow::Borrowed(text);
    };
    if address.contains('\n') || address.is_empty() {
        return Cow::Borrowed(text);
    }
    let label = ui.participant_name(serv, address);
    if label == address {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(format!("{}{label}:{rest}", &text[..indentation]))
    }
}

fn timestamp(msgid: Option<&str>, managed: bool) -> OffsetDateTime {
    if managed
        && let Some(value) = msgid
        && let Ok(id) = value.parse::<ulid::Ulid>()
        && id.to_string() == value
    {
        let nanos = i128::from(id.timestamp_ms()) * 1_000_000;
        clock::to_local(OffsetDateTime::from_unix_timestamp_nanos(nanos).unwrap())
    } else {
        clock::now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocal_message_timestamp_uses_the_ulid_milliseconds() {
        let ms = 1_800_000_000_123;
        let id = ulid::Ulid::from_parts(ms, 9).to_string();
        assert_eq!(
            timestamp(Some(&id), true).unix_timestamp_nanos(),
            i128::from(ms) * 1_000_000
        );
    }
}

// Temporary diagnostic markers for the installed first-run journey.
pub(crate) fn trace_first_run_reply(event: std::fmt::Arguments<'_>) {
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    if let Some(dir) = std::env::var_os("SLED_FIRST_RUN_REPLY_TRACE")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(std::path::Path::new(&dir).join("reply-tiny.log"))
    {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let _ = writeln!(file, "{} {}", now.as_micros(), event);
    }
}
