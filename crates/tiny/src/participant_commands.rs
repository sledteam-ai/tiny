use libtiny_common::{MsgSource, MsgTarget};

use super::{Cmd, CmdArgs, find_client};
use crate::utils;

pub(super) static MSG_CMD: Cmd = Cmd {
    name: "msg",
    cmd_fn: msg,
    summary: "Sends a message to a user",
    usage: "`/msg <nick> <message>`",
};

fn split_msg_args(args: &str) -> Option<(&str, &str)> {
    let mut char_indices = args.char_indices();

    // We could check for validity of the nick according to RFC 2812 but we do the simple thing for
    // now and and only check the first character, to avoid confusing the UI by returning a
    // `MsgSource::User` with a channel name as `nick`.
    match char_indices.next() {
        None => {
            return None;
        }
        Some((_, c)) => {
            if !utils::is_nick_first_char(c) {
                return None;
            }
        }
    }

    for (i, c) in char_indices {
        if c.is_whitespace() {
            return Some((&args[0..i], &args[i + 1..]));
        }
    }

    None
}

fn msg(args: CmdArgs) {
    let CmdArgs {
        args,
        ui,
        clients,
        src,
        ..
    } = args;
    let fail = || {
        ui.add_client_err_msg(&format!("Usage: {}", MSG_CMD.usage), &MsgTarget::CurrentTab);
    };

    let (target, msg) = match split_msg_args(args) {
        None => return fail(),
        Some((target, msg)) => {
            if msg.is_empty() {
                return fail();
            } else {
                (target, msg)
            }
        }
    };

    let src = if clients
        .iter()
        .any(|client| client.get_serv_name() == target)
    {
        MsgSource::Serv {
            serv: target.to_owned(),
        }
    } else {
        let serv = src.serv_name();
        let own_nick =
            find_client(clients, serv).map_or_else(String::new, |client| client.get_nick());
        let target = if [crate::sledserv::NICK, "nickserv", "chanserv"]
            .iter()
            .any(|nick| nick.eq_ignore_ascii_case(target))
        {
            target
        } else {
            match ui.resolve_participant(serv, target, &own_nick) {
                Ok(resolved) => resolved.unwrap_or(target),
                Err(error) => {
                    ui.add_client_err_msg(&error, &MsgTarget::CurrentTab);
                    return;
                }
            }
        };
        MsgSource::User {
            serv: serv.to_owned(),
            nick: target.to_owned(),
        }
    };

    crate::ui::send_msg(ui, clients, &src, msg.to_owned(), false);
}

////////////////////////////////////////////////////////////////////////////////////////////////////

pub(super) static NAMES_CMD: Cmd = Cmd {
    name: "names",
    cmd_fn: names,
    summary: "Shows users in channel",
    usage: "`/names`",
};

fn names(args: CmdArgs) {
    let CmdArgs {
        args,
        ui,
        src,
        clients,
        ..
    } = args;
    let words: Vec<&str> = args.split_whitespace().collect();

    let client = match find_client(clients, src.serv_name()) {
        None => {
            return;
        }
        Some(client) => client,
    };

    if let MsgSource::Chan { ref serv, ref chan } = src {
        let nicks_vec = client.get_chan_nicks(chan);
        let target = MsgTarget::Chan { serv, chan };
        let own_nick = client.get_nick();
        let display = |nick: &str| {
            let name =
                ui.conversation_label(serv, nick, None, nick.eq_ignore_ascii_case(&own_nick));
            if name == nick {
                nick.to_owned()
            } else {
                format!("{name} ({nick})")
            }
        };
        if words.is_empty() {
            let names = nicks_vec
                .iter()
                .map(|nick| display(nick))
                .collect::<Vec<_>>();
            ui.add_client_msg(
                &format!("{} users: {}", names.len(), names.join(", ")),
                &target,
            );
        } else {
            let nick = match ui.resolve_participant(serv, words[0], &own_nick) {
                Ok(nick) => nick.unwrap_or(words[0]),
                Err(error) => {
                    ui.add_client_err_msg(&error, &target);
                    return;
                }
            };
            if nicks_vec.iter().any(|member| {
                member == nick || (ui.is_managed_server(serv) && member.eq_ignore_ascii_case(nick))
            }) {
                ui.add_client_msg(&format!("{} is online", display(nick)), &target);
            } else {
                ui.add_client_msg(&format!("{nick} is not in the channel"), &target);
            }
        }
    } else {
        ui.add_client_err_msg("/names only supported in chan tabs", &MsgTarget::CurrentTab);
    }
}

////////////////////////////////////////////////////////////////////////////////////////////////////

pub(super) static NICK_CMD: Cmd = Cmd {
    name: "nick",
    cmd_fn: nick,
    summary: "Sets your nick",
    usage: "`/nick <nick>`",
};

fn nick(args: CmdArgs) {
    let CmdArgs {
        args,
        ui,
        clients,
        src,
        ..
    } = args;
    let words: Vec<&str> = args.split_whitespace().collect();
    if words.len() == 1 {
        if let Some(client) = find_client(clients, src.serv_name()) {
            if ui.is_managed_server(src.serv_name()) {
                ui.add_client_err_msg(
                    "Tiny chooses a nickname for each managed Vocal connection",
                    &MsgTarget::CurrentTab,
                );
            } else {
                client.nick(words[0]);
            }
        }
    } else {
        ui.add_client_err_msg(
            &format!("Usage: {}", NICK_CMD.usage),
            &MsgTarget::CurrentTab,
        );
    }
}

#[test]
fn test_msg_args() {
    assert_eq!(split_msg_args("foo,bar"), None);
    assert_eq!(split_msg_args("foo bar"), Some(("foo", "bar")));
    assert_eq!(split_msg_args("foo, bar"), Some(("foo,", "bar"))); // nick not valid according to RFC but whatever
    assert_eq!(split_msg_args("foo ,bar"), Some(("foo", ",bar")));
    assert_eq!(split_msg_args("#blah blah"), None);
}
