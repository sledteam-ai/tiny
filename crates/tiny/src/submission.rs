//! IRC submission and local presentation for interactive compositions.

use libtiny_client::Client;
use libtiny_common::{MsgSource, MsgTarget, clock};

use super::UI;

pub(super) fn send_lines(ui: &UI, clients: &mut [Client], src: &MsgSource, lines: Vec<String>) {
    send_composition(ui, clients, src, lines, false, true);
}

pub(crate) fn send_msg(
    ui: &UI,
    clients: &mut [Client],
    src: &MsgSource,
    msg: String,
    is_action: bool,
) {
    send_composition(ui, clients, src, vec![msg], is_action, false);
}

fn send_composition(
    ui: &UI,
    clients: &mut [Client],
    src: &MsgSource,
    lines: Vec<String>,
    is_action: bool,
    from_composer: bool,
) {
    if lines.is_empty() {
        return;
    }
    if src.serv_name() == "mentions" {
        if clients.is_empty() {
            ui.add_client_err_msg(
                "No connected server found, please use `/connect <server>` to connect to a server",
                &MsgTarget::CurrentTab,
            );
        } else {
            ui.add_client_err_msg(
                "You are on the mentions tab, please use `/switch <tab name>` to switch to a tab",
                &MsgTarget::CurrentTab,
            );
        }
        return;
    }

    // We only remove a client when its server tab is closed (which also closes its channel tabs),
    // so if a tab exists its client must also be available.
    let client = clients
        .iter_mut()
        .find(|client| client.get_serv_name() == src.serv_name())
        .unwrap();

    // `ui_target`: Where to show the message on ui.
    // `msg_target`: Actual PRIVMSG target to send to the server.
    let (ui_target, msg_target): (MsgTarget, &str) = {
        match src {
            MsgSource::Serv { .. } => {
                // We don't split raw messages to 512-bytes long chunks.
                for line in &lines {
                    if ui.is_managed_server(src.serv_name()) && raw_nick_command(line) {
                        ui.add_client_err_msg(
                            "Tiny chooses a nickname for each managed Vocal connection",
                            &MsgTarget::CurrentTab,
                        );
                    } else {
                        client.raw_msg(line);
                    }
                }
                return;
            }

            MsgSource::Chan { serv, chan } => (MsgTarget::Chan { serv, chan }, chan.display()),

            MsgSource::User { serv, nick } => {
                (crate::irc_chat::outgoing_user_target(serv, nick), nick)
            }
        }
    };

    let mut addressed_lines = None;
    if matches!(src, MsgSource::Chan { .. })
        && !is_action
        && let Some((name, message)) = lines[0].trim_start().split_once(':')
    {
        match ui.resolve_participant(src.serv_name(), name, &client.get_nick()) {
            Ok(Some(nick)) if name != nick => {
                let mut replacement = lines.clone();
                let indent = lines[0].len() - lines[0].trim_start().len();
                replacement[0] = format!("{}{nick}:{message}", &lines[0][..indent]);
                addressed_lines = Some(replacement);
            }
            Ok(_) => {}
            Err(error) => {
                ui.add_client_err_msg(&error, &ui_target);
                if from_composer {
                    ui.ui.restore_composition(&lines, &ui_target);
                }
                return;
            }
        }
    }
    let wire_lines = addressed_lines.as_deref().unwrap_or(&lines);

    let needs_batch = !is_action
        && (lines.len() > 1
            || client
                .split_privmsg(msg_target.len(), &wire_lines[0])
                .next()
                != Some(wire_lines[0].as_str()));
    let echo_message = client.echo_message();
    if needs_batch {
        match client.try_multiline_privmsg(msg_target, wire_lines) {
            Ok(()) => {
                if !echo_message {
                    ui.add_multiline_privmsg(
                        &client.get_nick(),
                        &lines,
                        clock::now(),
                        &ui_target,
                        false,
                        None,
                        None,
                        ui.speaker_color(src.serv_name(), &client.get_nick(), None, true),
                    );
                }
                return;
            }
            Err(error) => {
                if ui.uses_session(src.serv_name())
                    && let Some(reason) = ui.sledteam_session.utterance_rejection(src, error)
                {
                    ui.add_client_err_msg(&reason, &ui_target);
                    ui.ui.restore_composition(&lines, &ui_target);
                    return;
                }
            }
        }
    }

    let ts = clock::now();
    let extra_len = msg_target.len() + if is_action { 9 } else { 0 };
    for (line, display) in wire_lines.iter().zip(&lines) {
        // Retain ordinary IRC's historical blank-line and fragmentation fallback.
        let msg = if from_composer && line.is_empty() {
            " "
        } else {
            line
        };
        for fragment in client.split_privmsg(extra_len, msg) {
            client.privmsg(msg_target, fragment, is_action);
            if display == "mushbot: beep" {
                crate::irc_chat::trace_first_run_reply(format_args!(
                    "request_queued target={msg_target} address={} server_echo={echo_message}",
                    fragment.split_once(':').map_or("", |(address, _)| address)
                ));
            }
            if !echo_message && line == display {
                ui.add_privmsg(
                    &client.get_nick(),
                    fragment,
                    ts,
                    &ui_target,
                    false,
                    is_action,
                );
            }
        }
        if !echo_message && line != display {
            ui.add_privmsg(
                &client.get_nick(),
                display,
                ts,
                &ui_target,
                false,
                is_action,
            );
        }
    }
}

fn raw_nick_command(line: &str) -> bool {
    line.split_ascii_whitespace()
        .find(|part| !part.starts_with(['@', ':']))
        .is_some_and(|command| command.eq_ignore_ascii_case("NICK"))
}
