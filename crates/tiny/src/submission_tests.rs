//! Local IRC fixture exercises real input events, client negotiation and receive reassembly.
use super::*;
use libtiny_client::{Event as ClientEvent, ServerInfo};
use libtiny_common::{ChanName, Event};
use libtiny_tui::test_utils::buffer_str;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

const CHANNEL: &str = "#01J00000000000000000000000";
const SERV: &str = "127.0.0.1";
const WIDTH: u16 = 120;
const HEIGHT: u16 = 100;

struct Fixture {
    ui: UI,
    tui: TUI,
    clients: Vec<Client>,
    events: mpsc::Receiver<ClientEvent>,
    wire: mpsc::Receiver<String>,
    input: mpsc::Sender<term_input::Event>,
    submissions: mpsc::Receiver<Event>,
    source: MsgSource,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // The client lifecycle ends with an explicit quit, as in the application.
        for client in &mut self.clients {
            client.quit(None);
        }
    }
}

impl Fixture {
    async fn new(limits: Option<(usize, usize)>, sledteam: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sent, wire) = mpsc::channel(128);
        let (ready, registered) = oneshot::channel();
        tokio::task::spawn_local(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut incoming = BufReader::new(read).lines();
            let mut ready = Some(ready);
            while let Some(line) = incoming.next_line().await.unwrap() {
                if line == "CAP LS 302" {
                    let caps = limits.map_or(String::new(), |(bytes, lines)| {
                        format!("batch draft/multiline=max-bytes={bytes},max-lines={lines}")
                    });
                    write
                        .write_all(format!(":test CAP * LS :{caps}\r\n").as_bytes())
                        .await
                        .unwrap();
                } else if line.starts_with("CAP REQ ") {
                    write
                        .write_all(b":test CAP * ACK :batch draft/multiline\r\n")
                        .await
                        .unwrap();
                } else if line == "CAP END" {
                    write
                        .write_all(b":test 001 musher :Welcome\r\n")
                        .await
                        .unwrap();
                    ready.take().unwrap().send(()).unwrap();
                } else if line.starts_with("USER ") || line.starts_with("NICK ") {
                    continue;
                } else {
                    if line == "PING :barrier" {
                        if sent.send(line).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    if sent.send(line.clone()).await.is_err() {
                        return;
                    }
                    // Echo explicit batches back through Tiny's existing receive reassembler.
                    let echo = if line.starts_with('@') {
                        let (tags, command) = line.split_once(' ').unwrap();
                        format!("{tags} :musher!u@h {command}\r\n")
                    } else {
                        format!(":musher!u@h {line}\r\n")
                    };
                    write.write_all(echo.as_bytes()).await.unwrap();
                }
            }
        });
        let (client, events) = Client::new(ServerInfo {
            addr: SERV.into(),
            port,
            tls: false,
            pass: None,
            user: None,
            realname: "Tiny test".into(),
            nicks: vec!["musher".into()],
            auto_join: Vec::new(),
            nickserv_ident: None,
            sasl_auth: None,
        });
        registered.await.unwrap();
        let (input, rcv_input) = mpsc::channel(10);
        let (tui, submissions) =
            TUI::run_test(WIDTH, HEIGHT, ReceiverStream::new(rcv_input).map(Ok));
        let session = if sledteam {
            SledteamSession::parse(&format!(
                r##"{{"schema_version":1,"terrain":[{{"channel":"{CHANNEL}","kind":"trail","label":"conversation"}}]}}"##
            )).unwrap()
        } else {
            SledteamSession::default()
        };
        let ui = UI::new(tui.clone(), None, session);
        ui.new_server_tab(SERV, None);
        let chan = ChanName::new(CHANNEL.into());
        ui.new_chan_tab(SERV, &chan);
        ui.focus_chan_tab(SERV, &chan);
        Self {
            ui,
            tui,
            clients: vec![client],
            events,
            wire,
            input,
            submissions,
            source: MsgSource::Chan {
                serv: SERV.into(),
                chan,
            },
        }
    }

    async fn submit(&mut self, text: &str, composer: bool) {
        use term_input::{Event as Input, Key};
        if composer {
            self.input.send(Input::Key(Key::Tab)).await.unwrap();
        }
        self.input.send(Input::String(text.into())).await.unwrap();
        self.input
            .send(Input::Key(if composer {
                Key::Ctrl('s')
            } else {
                Key::Char('\r')
            }))
            .await
            .unwrap();
        let event = self.submissions.recv().await.unwrap();
        match &event {
            Event::Lines { lines, source } => {
                assert!(composer);
                assert_eq!(lines.join("\n"), text);
                assert_eq!(source, &self.source);
            }
            Event::Msg { msg, source } => {
                assert!(!composer);
                assert_eq!(msg, text);
                assert_eq!(source, &self.source);
            }
            _ => panic!("unexpected submission event"),
        }
        handle_input_ev(&defaults(), &self.ui, &mut self.clients, event);
    }

    async fn logical_echo(&mut self) -> (String, bool) {
        loop {
            let event = self.events.recv().await.unwrap();
            let (message, multiline) = match event {
                ClientEvent::MultilineMsg(msg) => (msg, true),
                ClientEvent::Msg(msg) => (msg, false),
                _ => continue,
            };
            if let libtiny_wire::Cmd::PRIVMSG { msg, .. } = message.cmd {
                return (msg, multiline);
            }
        }
    }

    async fn barrier(&mut self) -> Vec<String> {
        self.clients[0].raw_msg("PING :barrier");
        let mut result = Vec::new();
        loop {
            let line = self.wire.recv().await.unwrap();
            if line == "PING :barrier" {
                return result;
            }
            assert!(line.len() + 2 <= 512, "{line}");
            result.push(line);
        }
    }

    fn screen(&self) -> String {
        self.ui.draw();
        buffer_str(&self.tui.get_front_buffer(), WIDTH, HEIGHT)
    }
}

fn defaults() -> config::Defaults {
    config::Defaults {
        nicks: vec!["musher".into()],
        realname: "Tiny test".into(),
        join: Vec::new(),
        tls: false,
    }
}

fn run(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        tokio::time::timeout(std::time::Duration::from_secs(10), test)
            .await
            .unwrap();
    });
}

use std::future::Future;

#[test]
fn submission_selects_transport_and_roundtrips_each_composition_once() {
    run(async {
        let mut f = Fixture::new(Some((16384, 64)), true).await;
        let long = format!("  {}  ", "é🙂 word ".repeat(100));
        let boundary = f.clients[0]
            .split_privmsg(CHANNEL.len(), &"x".repeat(1000))
            .next()
            .unwrap()
            .len();
        let compositions = [
            ("ordinary".to_owned(), false, false),
            ("x".repeat(boundary), false, false),
            ("x".repeat(boundary + 1), false, true),
            ("composer single line".to_owned(), true, false),
            (long.clone(), false, true),
            (" first \n\n last \n".to_owned(), true, true),
            (format!("\n{long}\n\n tail  \n"), true, true),
            (long.clone(), false, true),
        ];
        let mut references = std::collections::HashSet::new();
        for (index, (composition, composer, batch)) in compositions.iter().enumerate() {
            f.submit(composition, *composer).await;
            assert_eq!(f.logical_echo().await, (composition.clone(), *batch));
            let wire = f.barrier().await;
            if *batch {
                assert!(wire[0].starts_with("BATCH +"));
                let reference = wire[0].split_whitespace().nth(1).unwrap();
                assert!(references.insert(reference.to_owned()));
                assert_eq!(wire.last().unwrap(), &format!("BATCH -{}", &reference[1..]));
                if composition.contains(&long) {
                    assert!(
                        wire.iter()
                            .any(|line| line.contains(";draft/multiline-concat "))
                    );
                    assert!(wire.len() > 3);
                }
            } else {
                assert_eq!(wire, [format!("PRIVMSG {CHANNEL} :{composition}")]);
            }
            // Wrapped text and composer lines share a single attributed local presentation.
            assert_eq!(f.screen().matches("musher").count(), index + 1);
        }
    });
}

#[test]
fn sledteam_rejects_atomically_and_restores_recoverable_composer() {
    run(async {
        {
            let mut f = Fixture::new(None, true).await;
            f.submit("short", false).await;
            assert_eq!(f.barrier().await, [format!("PRIVMSG {CHANNEL} :short")]);
            assert_eq!(f.screen().matches("musher").count(), 1);
        }
        for (limits, diagnostic, text, composer) in [
            (
                None,
                "capability is unavailable",
                "long ".repeat(200),
                false,
            ),
            (
                None,
                "capability is unavailable",
                "one\n\n two  ".into(),
                true,
            ),
            (Some((20, 64)), "20 bytes", "long ".repeat(200), false),
            (Some((16384, 1)), "1 fragments", "é".repeat(600), true),
        ] {
            let mut f = Fixture::new(limits, true).await;
            f.submit(&text, composer).await;
            assert!(f.barrier().await.is_empty());
            let screen = f.screen();
            assert!(screen.contains(diagnostic), "{screen}");
            assert_eq!(
                screen.matches("musher").count(),
                0,
                "unexpected successful echo: {screen}"
            );
            // C-s submits the restored composer, preserving every byte and newline.
            f.input
                .send(term_input::Event::Key(term_input::Key::Ctrl('s')))
                .await
                .unwrap();
            assert!(
                matches!(f.submissions.recv().await.unwrap(), Event::Lines { lines, source }
                if lines.join("\n") == text && source == f.source)
            );
        }
    });
}

#[test]
fn ordinary_irc_fallback_and_specialised_paths_remain_available() {
    run(async {
        let mut f = Fixture::new(None, false).await;
        let long = "x".repeat(1200);
        f.submit(&long, false).await;
        let wire = f.barrier().await;
        assert!(wire.len() > 1);
        assert!(wire.iter().all(|line| line.starts_with("PRIVMSG ")));
        assert_eq!(
            wire.iter()
                .map(|line| line.split_once(" :").unwrap().1)
                .collect::<String>(),
            long
        );
        f.submit("one\n\ntwo", true).await;
        assert_eq!(
            f.barrier().await,
            [
                format!("PRIVMSG {CHANNEL} :one"),
                format!("PRIVMSG {CHANNEL} : "),
                format!("PRIVMSG {CHANNEL} :two")
            ]
        );
        {
            let mut f = Fixture::new(Some((20, 1)), false).await;
            f.submit(&long, false).await;
            let wire = f.barrier().await;
            assert!(wire.len() > 1);
            assert!(wire.iter().all(|line| line.starts_with("PRIVMSG ")));
        }
        // Capabilities must not change raw command, /msg parsing or CTCP action handling.
        let mut f = Fixture::new(Some((16384, 64)), false).await;
        crate::cmd::run_cmd(
            "msg friend hello",
            f.source.clone(),
            &defaults(),
            &f.ui,
            &mut f.clients,
        );
        assert_eq!(f.barrier().await, ["PRIVMSG friend :hello"]);
        let server = MsgSource::Serv { serv: SERV.into() };
        send_msg(&f.ui, &mut f.clients, &server, "WHO #channel".into(), false);
        assert_eq!(f.barrier().await, ["WHO #channel"]);
        send_msg(&f.ui, &mut f.clients, &f.source, "waves".into(), true);
        assert_eq!(
            f.barrier().await,
            [format!("PRIVMSG {CHANNEL} :\x01ACTION waves\x01")]
        );
        let mentions = MsgSource::Serv {
            serv: "mentions".into(),
        };
        send_msg(&f.ui, &mut f.clients, &mentions, "ignored".into(), false);
        assert!(f.barrier().await.is_empty());
        assert!(f.screen().contains("You are on the mentions tab"));
    });
}
