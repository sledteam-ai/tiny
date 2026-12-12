//! Sledteam-specific commands forwarded to SledServ.

use super::{Cmd, CmdArgs, find_client};
use libtiny_common::{MsgSource, MsgTarget};

static COMMANDS: [&Cmd; 6] = [
    &ETS_CMD,
    &HINT_CMD,
    &EXPEDITION_CMD,
    &SPAN_CMD,
    &TRAIL_CMD,
    &SHUTDOWN_CMD,
];

pub(super) fn commands() -> impl Iterator<Item = &'static Cmd> {
    COMMANDS.into_iter()
}

static HINT_CMD: Cmd = Cmd {
    name: "hint",
    cmd_fn: hint,
    summary: "Explain the purpose of this Terrain channel",
    usage: "`/hint`",
};

fn hint(args: CmdArgs) {
    if !args.args.is_empty() {
        return args
            .ui
            .show_command_feedback(&["Usage: /hint".to_owned()], &MsgTarget::CurrentTab);
    }
    send_sledserv(args, "hint");
}

static ETS_CMD: Cmd = Cmd {
    name: "ets",
    cmd_fn: ets,
    summary: "Browse Expeditions, Trails and Spans",
    usage: "`/ets`",
};

fn ets(args: CmdArgs) {
    if !args.args.is_empty() {
        return args
            .ui
            .show_command_feedback(&["Usage: /ets".to_owned()], &MsgTarget::CurrentTab);
    }

    let client = find_client(args.clients, args.src.serv_name());
    crate::ui::terrain_browser::open(
        args.ui,
        client.map(|client| &*client as &dyn crate::conn::Client),
        args.src,
    );
}

static EXPEDITION_CMD: Cmd = Cmd {
    name: "expedition",
    cmd_fn: expedition,
    summary: "Sends an expedition command to SledServ",
    usage: "`/expedition <arguments>`",
};

fn expedition(args: CmdArgs) {
    send_sledserv(args, "expedition");
}

static SPAN_CMD: Cmd = Cmd {
    name: "span",
    cmd_fn: span,
    summary: "Sends a span command to SledServ",
    usage: "`/span <arguments>`",
};

fn span(args: CmdArgs) {
    send_sledserv(args, "span");
}

static TRAIL_CMD: Cmd = Cmd {
    name: "trail",
    cmd_fn: trail,
    summary: "Sends a trail command to SledServ",
    usage: "`/trail <arguments>`",
};

fn trail(args: CmdArgs) {
    send_sledserv(args, "trail");
}

static SHUTDOWN_CMD: Cmd = Cmd {
    name: "shutdown",
    cmd_fn: shutdown,
    summary: "Shuts down the running Sledteam runtime",
    usage: "`/shutdown`",
};

fn shutdown(args: CmdArgs) {
    if !args.args.is_empty() {
        return args
            .ui
            .show_command_feedback(&["Usage: /shutdown".to_owned()], &MsgTarget::CurrentTab);
    }

    send_sledserv(args, "shutdown");
}

fn send_sledserv(args: CmdArgs, command: &str) {
    let CmdArgs {
        args,
        ui,
        clients,
        src,
        ..
    } = args;

    let msg = if args.is_empty() {
        command.to_owned()
    } else {
        format!("{command} {args}")
    };
    let client = find_client(clients, src.serv_name()).unwrap();
    send_request(ui, client, src, &msg, false);
}

pub(crate) fn send_request(
    ui: &crate::ui::UI,
    client: &dyn crate::conn::Client,
    src: MsgSource,
    command: &str,
    join: bool,
) {
    let request_id = ulid::Ulid::new().to_string();
    // Label resolution previously used a raw request with no Terrain origin.
    let origin = invocation_origin(&src, !join);
    let candidate = origin
        .filter(|_| ui.is_managed_server(src.serv_name()))
        .map(str::to_owned);
    let request = encode_request(command, &request_id, origin);
    if !client.sledserv_request_fits(&request, candidate.as_deref()) {
        ui.show_command_feedback(
            &["SledServ request exceeds one IRC message; shorten the command.".to_owned()],
            &MsgTarget::CurrentTab,
        );
        return;
    }
    let recorded = if join {
        ui.record_sledserv_join(src, command, &request_id)
    } else {
        ui.record_sledserv_request(src, command, &request_id)
    };
    if !recorded {
        ui.show_command_feedback(
            &["Unable to register SledServ request identifier.".to_owned()],
            &MsgTarget::CurrentTab,
        );
        return;
    }
    client.send_sledserv_request(&request, candidate.as_deref());
}

// An address is only a candidate Terrain identity. SledServ determines its kind.
fn invocation_origin(src: &MsgSource, include_origin: bool) -> Option<&str> {
    match (src, include_origin) {
        (MsgSource::Chan { chan, .. }, true) => chan
            .display()
            .strip_prefix('#')
            .filter(|id| crate::sledteam_session::is_canonical_ulid(id)),
        _ => None,
    }
}

fn encode_request(command: &str, request_id: &str, origin: Option<&str>) -> String {
    serde_json::json!({"schema_version":1,"request_id":request_id,"command":command,"origin":origin})
        .to_string()
}

pub(crate) fn tagged_request_frame(request: &str, origin: &str) -> Option<String> {
    const FRAME_LIMIT: usize = 512;
    const VOCAL_MAX_NICK_BYTES: usize = 32;

    if !crate::sledteam_session::is_canonical_ulid(origin) || request.contains(['\r', '\n', '\0']) {
        return None;
    }
    let privmsg = format!("PRIVMSG {} :{request}", crate::sledserv::NICK);
    let frame = format!("@+sledteam/origin={origin} {privmsg}");
    let relay_bytes = ":!sled@localhost ".len() + VOCAL_MAX_NICK_BYTES + privmsg.len() + 2;
    (frame.len() + 2 <= FRAME_LIMIT && relay_bytes <= FRAME_LIMIT).then_some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use libtiny_common::ChanName;

    #[test]
    fn tagged_frame_checks_complete_byte_budgets() {
        let id = "01J00000000000000000000000";
        let relay_prefix = format!(
            ":{}!sled@localhost PRIVMSG {} :",
            "n".repeat(32),
            crate::sledserv::NICK
        );
        let max_request_bytes = 512 - relay_prefix.len() - 2;
        let base = encode_request("", id, Some(id));
        let padding = max_request_bytes - base.len();
        let command = format!("{}{}", "é".repeat(padding / 2), "x".repeat(padding % 2));
        let request = encode_request(&command, id, Some(id));
        let frame = tagged_request_frame(&request, id).unwrap();
        assert!(frame.len() + 2 <= 512);
        assert_eq!(relay_prefix.len() + request.len() + 2, 512);
        let (tag, body) = frame.split_once(' ').unwrap();
        assert_eq!(tag, format!("@+sledteam/origin={id}"));
        let envelope: serde_json::Value =
            serde_json::from_str(body.strip_prefix("PRIVMSG SledServ :").unwrap()).unwrap();
        assert_eq!(envelope["origin"], id);
        assert_eq!(envelope["command"], command);
        assert!(tagged_request_frame(&format!("{request} "), id).is_none());
        assert!(tagged_request_frame(&"x".repeat(512), id).is_none());
        assert!(tagged_request_frame(&request, &id.to_lowercase()).is_none());
    }

    #[test]
    fn sends_only_canonical_addresses_and_preserves_command_body() {
        for (channel, expected) in [
            (
                "#01J00000000000000000000000",
                Some("01J00000000000000000000000"),
            ),
            (
                "#01J00000000000000000000001",
                Some("01J00000000000000000000001"),
            ),
            ("#a label", None),
            ("#01j00000000000000000000000", None),
        ] {
            let source = MsgSource::Chan {
                serv: "irc".into(),
                chan: ChanName::new(channel.into()),
            };
            let command = "trail add a \"quoted\" name {with braces}";
            let value: serde_json::Value = serde_json::from_str(&encode_request(
                command,
                "01J00000000000000000000000",
                invocation_origin(&source, true),
            ))
            .unwrap();
            assert_eq!(value["origin"], serde_json::json!(expected));
            assert_eq!(value["command"], command);
        }
        for source in [
            MsgSource::Serv { serv: "irc".into() },
            MsgSource::User {
                serv: "irc".into(),
                nick: "alice".into(),
            },
        ] {
            let value: serde_json::Value = serde_json::from_str(&encode_request(
                "ets",
                "01J00000000000000000000000",
                invocation_origin(&source, true),
            ))
            .unwrap();
            assert!(value["origin"].is_null());
        }
    }
}
