use crate::{conn, sledserv, ui::UI};
use libtiny_common::{ChanName, ChanNameRef, MsgSource};
use libtiny_tui::TUI;
use libtiny_wire::{Cmd, Msg, MsgTarget, Pfx};
use std::{cell::Cell, rc::Rc, time::Duration};
use tokio::sync::mpsc;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};

const SERV: &str = "irc";
const ID: &str = "01J00000000000000000000000";
struct Client(Rc<Cell<usize>>);
impl conn::Client for Client {
    fn send_sledserv_request(&self, _: &str, _: Option<&str>) {
        panic!("unexpected request");
    }
    fn get_serv_name(&self) -> &str {
        SERV
    }
    fn get_nick(&self) -> String {
        "musher".into()
    }
    fn is_nick_accepted(&self) -> bool {
        true
    }
    fn join(&self, _: &ChanNameRef) -> bool {
        self.0.set(self.0.get() + 1);
        true
    }
}
fn origin() -> MsgSource {
    MsgSource::Serv { serv: SERV.into() }
}
fn run(test: impl AsyncFn(UI, TUI, Client)) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let (_input, receiver) = mpsc::channel::<term_input::Event>(10);
        let (tui, _events) = TUI::run_test(80, 12, ReceiverStream::new(receiver).map(Ok));
        let ui = UI::new(
            tui.clone(),
            None,
            crate::sledteam_session::SledteamSession::default(),
        );
        ui.new_server_tab(SERV, None);
        test(ui, tui, Client(Rc::new(Cell::new(0)))).await;
    });
}
fn receive(ui: &UI, client: &Client, cmd: Cmd) {
    conn::handle_conn_ev(
        ui,
        client,
        libtiny_client::Event::Msg(Msg {
            tags: vec![],
            pfx: Some(Pfx::User {
                nick: sledserv::NICK.into(),
                user: "u@h".into(),
            }),
            cmd,
        }),
    );
}

#[test]
fn correlated_label_resolution_preserves_foreground_join_and_ignores_duplicates() {
    run(async |ui, tui, client| {
        assert!(ui.record_sledserv_join(origin(), "channel resolve wheel", ID));
        let packet = serde_json::json!({"schema_version":1,"request_id":ID,"command":"channel.resolve","status":"ok","data":{"ulid":ID,"label":"wheel"}}).to_string();
        for _ in 0..2 {
            receive(
                &ui,
                &client,
                Cmd::PRIVMSG {
                    ctcp: None,
                    is_notice: false,
                    target: MsgTarget::User("musher".into()),
                    msg: packet.clone(),
                },
            );
        }
        assert_eq!(client.0.get(), 1);
        assert!(ui.pending_sledserv_origins().is_empty());
        assert_eq!(
            ui.display_channel(SERV, &ChanName::new(format!("#{ID}"))),
            "wheel"
        );
        conn::handle_conn_ev(
            &ui,
            &client,
            libtiny_client::Event::Msg(Msg {
                tags: vec![],
                pfx: Some(Pfx::User {
                    nick: "musher".into(),
                    user: "u@h".into(),
                }),
                cmd: Cmd::JOIN {
                    chan: ChanName::new(format!("#{ID}")),
                },
            }),
        );
        assert_eq!(
            tui.current_tab(),
            Some(MsgSource::Chan {
                serv: SERV.into(),
                chan: ChanName::new(format!("#{ID}"))
            })
        );
    });
}

#[test]
fn disconnect_and_remote_close_clear_pending_requests() {
    run(async |ui, _tui, client| {
        for event in [
            libtiny_client::Event::Disconnected,
            libtiny_client::Event::ConnectionClosed,
        ] {
            assert!(ui.record_sledserv_request(origin(), "ets", ID));
            conn::handle_conn_ev(&ui, &client, event);
            assert!(ui.pending_sledserv_origins().is_empty());
        }
    });
}

#[test]
fn task_end_and_cancellation_clear_requests_without_clearing_replacement() {
    run(async |ui, _tui, client| {
        let (sender, receiver) = mpsc::channel(1);
        let task = tokio::task::spawn_local(conn::task_with_linger(
            receiver,
            ui.clone(),
            Box::new(Client(client.0.clone())),
            Duration::ZERO,
        ));
        tokio::task::yield_now().await;
        assert!(ui.record_sledserv_request(origin(), "ets", ID));
        drop(sender);
        task.await.unwrap();
        assert!(ui.pending_sledserv_origins().is_empty());
        let (_sender, receiver) = mpsc::channel(1);
        let task = tokio::task::spawn_local(conn::task(receiver, ui.clone(), Box::new(client)));
        tokio::task::yield_now().await;
        assert!(ui.record_sledserv_request(origin(), "ets", ID));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(ui.pending_sledserv_origins().is_empty());
        let old = sledserv::ConnectionLifetime::begin(&ui, SERV);
        let replacement = sledserv::ConnectionLifetime::begin(&ui, SERV);
        assert!(ui.record_sledserv_request(origin(), "ets", ID));
        drop(old);
        assert_eq!(ui.pending_sledserv_origins(), [origin()]);
        drop(replacement);
        assert!(ui.pending_sledserv_origins().is_empty());
    });
}
