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
    let request = encode_request(&src, command, &request_id, !join);
    if !client.sledserv_request_fits(&request) {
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
    client.send_sledserv_request(&request);
}

// An address is only a candidate Terrain identity. SledServ determines its kind.
fn encode_request(
    src: &MsgSource,
    command: &str,
    request_id: &str,
    include_origin: bool,
) -> String {
    let origin = match (src, include_origin) {
        (MsgSource::Chan { chan, .. }, true) => chan
            .display()
            .strip_prefix('#')
            .filter(|id| crate::sledteam_session::is_canonical_ulid(id)),
        _ => None,
    };
    serde_json::json!({"schema_version":1,"request_id":request_id,"command":command,"origin":origin}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use libtiny_common::ChanName;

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
                &source,
                command,
                "01J00000000000000000000000",
                true,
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
                &source,
                "ets",
                "01J00000000000000000000000",
                true,
            ))
            .unwrap();
            assert!(value["origin"].is_null());
        }
    }
}
