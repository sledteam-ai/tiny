//! Arrival scheduling through the real connection event loop and painted front buffer.
use crate::{conn, sledserv, sledteam_session::SledteamSession, ui::UI};
use libtiny_common::{ChanName, MsgSource};
use libtiny_tui::{TUI, test_utils::buffer_str};
use libtiny_wire::{Cmd, Msg, MsgTarget, Pfx};
use std::{cell::RefCell, rc::Rc};
use tokio::sync::mpsc;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};

const SERV: &str = "irc";
const CAMP: &str = "#01J00000000000000000000000";
const TRAIL: &str = "#01J00000000000000000000001";
const SPAN: &str = "#01J00000000000000000000002";

#[derive(Clone, Default)]
struct Client(Rc<RefCell<Vec<String>>>);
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
    fn send_sledserv_request(&self, request: &str, _origin: Option<&str>) {
        self.0.borrow_mut().push(request.into());
    }
}
fn session(initial: bool) -> SledteamSession {
    let mut descriptor = serde_json::json!({"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"operator"},"terrain":[
        {"channel":CAMP,"kind":"expedition","label":"camp"},
        {"channel":TRAIL,"kind":"trail","label":"Explore"},
        {"channel":SPAN,"kind":"span","label":"Implement"}
    ]});
    if initial {
        descriptor["initial_camp_hint"] = serde_json::json!(CAMP);
    }
    SledteamSession::parse(&descriptor.to_string()).unwrap()
}
fn message(nick: &str, cmd: Cmd) -> libtiny_client::Event {
    libtiny_client::Event::Msg(Msg {
        tags: vec![],
        pfx: Some(Pfx::User {
            nick: nick.into(),
            user: "u@h".into(),
        }),
        cmd,
    })
}
fn join(channel: &str) -> libtiny_client::Event {
    message(
        "musher",
        Cmd::JOIN {
            chan: ChanName::new(channel.into()),
        },
    )
}
async fn pump() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}
async fn arrive() {
    tokio::time::advance(crate::camp_arrival::CAMP_ARRIVAL_INTERVAL * 2).await;
    pump().await;
}
fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        tokio::time::pause();
        test.await;
    });
}
struct Fixture {
    ui: UI,
    tui: TUI,
    client: Client,
    send: mpsc::Sender<libtiny_client::Event>,
    input: mpsc::Sender<term_input::Event>,
    task: tokio::task::JoinHandle<()>,
    width: u16,
    height: u16,
}
impl Fixture {
    async fn new(initial: bool, width: u16, height: u16) -> Self {
        let (input, receiver) = mpsc::channel(10);
        let (tui, _events) = TUI::run_test(width, height, ReceiverStream::new(receiver).map(Ok));
        let ui = UI::new(tui.clone(), None, session(initial));
        ui.new_server_tab(SERV, None);
        let client = Client::default();
        let (send, receiver) = mpsc::channel(10);
        let task =
            tokio::task::spawn_local(conn::task(receiver, ui.clone(), Box::new(client.clone())));
        pump().await;
        Self {
            ui,
            tui,
            client,
            send,
            input,
            task,
            width: width.into(),
            height: height.into(),
        }
    }
    async fn event(&self, event: libtiny_client::Event) {
        self.send.send(event).await.unwrap();
        pump().await;
    }
    fn screen(&self) -> String {
        buffer_str(&self.tui.get_front_buffer(), self.width, self.height)
    }
    fn requests(&self) -> usize {
        self.client.0.borrow().len()
    }
    fn request(&self, index: usize) -> serde_json::Value {
        serde_json::from_str(&self.client.0.borrow()[index]).unwrap()
    }
    async fn reply(&self, request: &serde_json::Value, text: &str) {
        let event = message(
            sledserv::NICK,
            Cmd::PRIVMSG {
                ctcp: None,
                is_notice: false,
                target: MsgTarget::User("musher".into()),
                msg: serde_json::json!({"schema_version":1,"request_id":request["request_id"],
                "command":"travel.hint","status":"ok","data":{"kind":"expedition","text":text}})
                .to_string(),
            },
        );
        // The client emits a single MultilineMsg after reconstructing long envelopes.
        let event = match event {
            libtiny_client::Event::Msg(msg) if text.len() > 512 => {
                libtiny_client::Event::MultilineMsg(msg)
            }
            event => event,
        };
        self.event(event).await;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[test]
fn camp_is_painted_before_one_automatic_request_and_reply_uses_existing_rendering() {
    run(async {
        for (width, height) in [(100, 24), (60, 12)] {
            let f = Fixture::new(true, width, height).await;
            f.event(message(
                "someone",
                Cmd::JOIN {
                    chan: ChanName::new(CAMP.into()),
                },
            ))
            .await;
            f.event(join(TRAIL)).await;
            assert_eq!(f.requests(), 0);
            f.event(join(CAMP)).await;
            assert!(f.screen().contains("camp"));
            assert_eq!(f.requests(), 0);
            f.input
                .send(term_input::Event::Key(term_input::Key::Char('x')))
                .await
                .unwrap();
            pump().await;
            assert!(f.screen().contains('x'));
            f.event(message(
                "someone",
                Cmd::PRIVMSG {
                    ctcp: None,
                    is_notice: false,
                    target: MsgTarget::Chan(ChanName::new(CAMP.into())),
                    msg: "Live network message".into(),
                },
            ))
            .await;
            assert!(f.screen().contains("Live network message"));
            assert_eq!(f.requests(), 0);
            arrive().await;
            assert_eq!(f.requests(), 1);
            let request = f.request(0);
            assert_eq!(request["command"], "hint");
            assert_eq!(request["origin"], &CAMP[1..]);
            assert_eq!(request["schema_version"], 1);
            f.reply(
                &request,
                &format!(
                    "{}\nScope guidance.\nKeep exploring here.",
                    "Planning guidance. ".repeat(50)
                ),
            )
            .await;
            assert!(f.screen().contains("Scope guidance."));
            assert!(f.screen().contains("Keep exploring here."));
            assert!(!f.screen().contains("schema_version"));
            assert!(!f.screen().contains("travel.hint"));
            assert!(f.ui.pending_sledserv_origins().is_empty());
            f.event(join(CAMP)).await;
            f.event(libtiny_client::Event::Disconnected).await;
            f.event(libtiny_client::Event::Connected).await;
            f.event(join(CAMP)).await;
            arrive().await;
            assert_eq!(f.requests(), 1);
        }
    });
}
#[test]
fn manual_hint_and_response_are_immediate_while_automatic_hint_is_pending() {
    run(async {
        let f = Fixture::new(true, 80, 20).await;
        f.event(join(CAMP)).await;
        let source = MsgSource::Chan {
            serv: SERV.into(),
            chan: ChanName::new(CAMP.into()),
        };
        crate::cmd::sledteam::send_request(&f.ui, &f.client, source, "hint", false);
        assert_eq!(f.requests(), 1);
        let manual = f.request(0);
        f.reply(&manual, "Manual guidance").await;
        assert!(f.screen().contains("Manual guidance"));
        arrive().await;
        assert_eq!(f.requests(), 2);
        assert_ne!(f.request(1)["request_id"], manual["request_id"]);
    });
}

#[test]
fn long_hint_replies_follow_request_ids_back_to_each_origin() {
    run(async {
        let f = Fixture::new(false, 100, 24).await;
        for channel in [CAMP, TRAIL, SPAN] {
            f.event(join(channel)).await;
            crate::cmd::sledteam::send_request(
                &f.ui,
                &f.client,
                MsgSource::Chan {
                    serv: SERV.into(),
                    chan: ChanName::new(channel.into()),
                },
                "hint",
                false,
            );
        }
        assert_eq!(f.requests(), 3);
        for (index, channel, label) in [
            (2, SPAN, "Span guidance"),
            (1, TRAIL, "Trail guidance"),
            (0, CAMP, "Camp guidance"),
        ] {
            let request = f.request(index);
            assert_eq!(request["origin"], &channel[1..]);
            f.reply(
                &request,
                &format!("{}\n{label}", "Readable guidance. ".repeat(50)),
            )
            .await;
        }
        assert!(f.ui.pending_sledserv_origins().is_empty());
        for (channel, expected, others) in [
            (CAMP, "Camp guidance", ["Trail guidance", "Span guidance"]),
            (TRAIL, "Trail guidance", ["Camp guidance", "Span guidance"]),
            (SPAN, "Span guidance", ["Camp guidance", "Trail guidance"]),
        ] {
            f.tui.focus_chan_tab(SERV, &ChanName::new(channel.into()));
            f.tui.draw();
            let screen = f.screen();
            assert!(screen.contains(expected), "{screen}");
            for other in others {
                assert!(!screen.contains(other));
            }
            assert!(!screen.contains("schema_version"));
            assert!(!screen.contains("travel.hint"));
        }
    });
}
#[test]
fn pending_arrival_is_cancelled_without_replay() {
    run(async {
        for cancellation in [
            "disconnect",
            "closed",
            "part",
            "kick",
            "focus",
            "close",
            "quit",
            "replacement",
            "task-end",
            "shutdown",
        ] {
            let f = Fixture::new(true, 80, 20).await;
            f.event(join(CAMP)).await;
            match cancellation {
                "disconnect" => f.event(libtiny_client::Event::Disconnected).await,
                "closed" => f.event(libtiny_client::Event::ConnectionClosed).await,
                "part" => {
                    f.event(message(
                        "musher",
                        Cmd::PART {
                            chan: ChanName::new(CAMP.into()),
                            msg: None,
                        },
                    ))
                    .await
                }
                "kick" => {
                    f.event(message(
                        "operator",
                        Cmd::Other {
                            cmd: "KICK".into(),
                            params: vec![CAMP.into(), "musher".into()],
                        },
                    ))
                    .await
                }
                "focus" => {
                    // No UI or connection event between TUI-only focus changes.
                    f.tui.new_chan_tab(SERV, &ChanName::new(TRAIL.into()));
                    f.tui.focus_chan_tab(SERV, &ChanName::new(TRAIL.into()));
                    f.tui.draw();
                    f.tui.focus_chan_tab(SERV, &ChanName::new(CAMP.into()));
                    f.tui.draw();
                }
                "close" => {
                    f.ui.close_chan_tab(SERV, &ChanName::new(CAMP.into()));
                    f.ui.draw();
                }
                "quit" => f.ui.quit(None),
                "replacement" => {
                    let _replacement = sledserv::ConnectionLifetime::begin(&f.ui, SERV);
                }
                "task-end" => {
                    f.task.abort();
                    pump().await;
                }
                "shutdown" => {
                    f.event(message(
                        "server",
                        Cmd::ERROR {
                            msg: "SLEDTEAM_SHUTDOWN Sledteam runtime is shutting down".into(),
                        },
                    ))
                    .await
                }
                _ => unreachable!(),
            }
            arrive().await;
            assert_eq!(f.requests(), 0, "{cancellation}");
            let (send, receiver) = mpsc::channel(10);
            let task = tokio::task::spawn_local(conn::task(
                receiver,
                f.ui.clone(),
                Box::new(f.client.clone()),
            ));
            send.send(join(CAMP)).await.unwrap();
            pump().await;
            arrive().await;
            assert_eq!(f.requests(), 0, "replay after {cancellation}");
            task.abort();
        }
    });
}
#[test]
fn established_installation_has_no_automatic_hint() {
    run(async {
        let f = Fixture::new(false, 80, 20).await;
        f.event(join(CAMP)).await;
        arrive().await;
        assert_eq!(f.requests(), 0);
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
