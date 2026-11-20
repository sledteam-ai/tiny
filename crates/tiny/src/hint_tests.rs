use crate::{conn, sledserv, sledteam_session::SledteamSession, ui::UI};
use libtiny_common::{ChanName, MsgSource};
use libtiny_tui::{TUI, test_utils::buffer_str};
use libtiny_wire::{Cmd, Msg, MsgTarget, Pfx};
use std::cell::RefCell;
use tokio::sync::mpsc;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};

const SERV: &str = "irc";
const CAMP: &str = "#01J00000000000000000000000";
const TRAIL: &str = "#01J00000000000000000000001";

#[derive(Default)]
struct Client(RefCell<Vec<String>>);
impl conn::Client for Client {
    fn get_serv_name(&self) -> &str {
        SERV
    }
    fn get_nick(&self) -> String {
        "musher".into()
    }
    fn is_nick_accepted(&self) -> bool {
        true
    }
    fn send_sledserv_request(&self, request: &str) {
        self.0.borrow_mut().push(request.into());
    }
}

fn session(initial: bool) -> SledteamSession {
    let mut descriptor = serde_json::json!({"schema_version":1,"terrain":[
        {"channel":CAMP,"kind":"expedition","label":"camp"},
        {"channel":TRAIL,"kind":"trail","label":"Explore"}
    ]});
    if initial {
        descriptor["initial_camp_hint"] = serde_json::json!(CAMP);
    }
    SledteamSession::parse(&descriptor.to_string()).unwrap()
}

fn receive(ui: &UI, client: &Client, nick: &str, cmd: Cmd) {
    conn::handle_conn_ev(
        ui,
        client,
        libtiny_client::Event::Msg(Msg {
            tags: vec![],
            pfx: Some(Pfx::User {
                nick: nick.into(),
                user: "u@h".into(),
            }),
            cmd,
        }),
    );
}
fn join(ui: &UI, client: &Client, nick: &str, channel: &str) {
    receive(
        ui,
        client,
        nick,
        Cmd::JOIN {
            chan: ChanName::new(channel.into()),
        },
    );
}

#[test]
fn initial_camp_arrival_uses_manual_request_and_rendering_once_across_reconnects() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let (_input, receiver) = mpsc::channel::<term_input::Event>(10);
        let (tui, _events) = TUI::run_test(100, 15, ReceiverStream::new(receiver).map(Ok));
        let ui = UI::new(tui.clone(), None, session(true));
        ui.new_server_tab(SERV, None);
        let client = Client::default();
        join(&ui, &client, "someone", CAMP);
        join(&ui, &client, "musher", TRAIL);
        assert!(client.0.borrow().is_empty());
        join(&ui, &client, "musher", CAMP);
        assert_eq!(client.0.borrow().len(), 1);
        let request: serde_json::Value = serde_json::from_str(&client.0.borrow()[0]).unwrap();
        assert_eq!(request["command"], "hint");
        assert_eq!(request["origin"], &CAMP[1..]);
        assert_eq!(request["schema_version"], 1);
        let text = "Provisional scope guidance.\nKeep exploring here.";
        let packet = serde_json::json!({"schema_version":1,"request_id":request["request_id"],
            "command":"travel.hint","status":"ok","data":{"kind":"expedition","text":text}})
        .to_string();
        receive(
            &ui,
            &client,
            sledserv::NICK,
            Cmd::PRIVMSG {
                ctcp: None,
                is_notice: false,
                target: MsgTarget::User("musher".into()),
                msg: packet,
            },
        );
        ui.focus_chan_tab(SERV, &ChanName::new(CAMP.into()));
        ui.draw();
        let rendered = buffer_str(&tui.get_front_buffer(), 100, 15);
        assert!(rendered.contains("Provisional scope guidance."));
        assert!(rendered.contains("Keep exploring here."));
        assert!(!rendered.contains("schema_version"));
        assert!(!rendered.contains("travel.hint"));
        assert!(ui.pending_sledserv_origins().is_empty());
        join(&ui, &client, "musher", CAMP); // revisit
        let replacement = ui.clone();
        let lifetime = sledserv::ConnectionLifetime::begin(&replacement, SERV);
        drop(lifetime); // disconnect clears requests, not launch intent consumption
        join(&replacement, &client, "musher", CAMP);
        assert_eq!(client.0.borrow().len(), 1);
        let source = MsgSource::Chan {
            serv: SERV.into(),
            chan: ChanName::new(CAMP.into()),
        };
        crate::cmd::sledteam::send_request(&replacement, &client, source.clone(), "hint", false);
        assert_eq!(client.0.borrow().len(), 2);
        assert_eq!(replacement.pending_sledserv_origins(), [source]);
        let manual: serde_json::Value = serde_json::from_str(&client.0.borrow()[1]).unwrap();
        assert_ne!(manual["request_id"], request["request_id"]);
        let packet = serde_json::json!({"schema_version":1,"request_id":manual["request_id"],
            "command":"travel.hint","status":"ok","data":{"kind":"expedition","text":text}})
        .to_string();
        receive(
            &replacement,
            &client,
            sledserv::NICK,
            Cmd::PRIVMSG {
                ctcp: None,
                is_notice: false,
                target: MsgTarget::User("musher".into()),
                msg: packet,
            },
        );
        assert!(replacement.pending_sledserv_origins().is_empty());
        let normal = UI::new(tui, None, session(false));
        normal.new_server_tab(SERV, None);
        join(&normal, &client, "musher", CAMP);
        assert_eq!(client.0.borrow().len(), 2);
    });
}

#[test]
fn initial_hint_signal_must_identify_an_expedition_in_the_launch_snapshot() {
    for (channel, kind) in [(CAMP, "trail"), (CAMP, "span"), (TRAIL, "expedition")] {
        let descriptor = serde_json::json!({"schema_version":1,"initial_camp_hint":CAMP,
            "terrain":[{"channel":channel,"kind":kind,"label":"scope"}]});
        assert!(SledteamSession::parse(&descriptor.to_string()).is_err());
    }
}
