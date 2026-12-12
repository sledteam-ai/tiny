//! A loopback IRC peer drives Tiny's actual connection task and terminal buffer.

use std::path::PathBuf;

use libtiny_client::{Client, ServerInfo};
use libtiny_common::{ChanName, ChanNameRef, MsgSource};
use libtiny_logger::Logger;
use libtiny_tui::{HistoryCursor, TUI, test_utils::buffer_str};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        TcpListener,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::{Duration, timeout},
};

use crate::{conn, joins, sledteam_session::SledteamSession, ui::UI};

pub(crate) const SERV: &str = "127.0.0.1";
const A: &str = "#01J00000000000000000000001";
const B: &str = "#01J00000000000000000000002";
const UNKNOWN: &str = "#01J00000000000000000000003";
pub(crate) const ME: &str = "role-01J000000000000000000000A0";
const PEER: &str = "role-01J000000000000000000000A1";
const FIRST: &str = "01J00000000000000000000011";
const OVERLAP: &str = "01J00000000000000000000012";
const MULTILINE: &str = "01J00000000000000000000013";
const MIDDLE: &str = "01J00000000000000000000015";
const LAST: &str = "01J00000000000000000000014";
const WAIT: Duration = Duration::from_secs(3);
pub(crate) const WIDTH: u16 = 100;
const HEIGHT: u16 = 18;
pub(crate) const CAPABILITIES: &str = "batch draft/multiline=max-bytes=16384,max-lines=64 message-tags server-time draft/chathistory echo-message";

pub(crate) struct Fixture {
    pub(crate) ui: UI,
    pub(crate) tui: TUI,
    pub(crate) client: Client,
    listener: TcpListener,
    read: Lines<BufReader<OwnedReadHalf>>,
    write: OwnedWriteHalf,
    input: mpsc::Sender<term_input::Event>,
    logs: PathBuf,
}

impl Fixture {
    pub(crate) async fn connect(capabilities: &str) -> Self {
        let session = SledteamSession::parse(
            &serde_json::json!({
                "schema_version": 2, "musher_nick": ME,
                "mushbot_nick": PEER,
                "colours": {"musher": "green", "mushbot": "magenta"},
                "participants": {ME: "operator", PEER: "current name"},
                "terrain": [
                    {"channel": A, "kind": "trail", "label": "Alpha"},
                    {"channel": B, "kind": "span", "label": "Beta"}
                ]
            })
            .to_string(),
        )
        .unwrap();
        Self::start(capabilities, session, Vec::new()).await
    }

    pub(crate) async fn connect_with_autojoin(
        session: SledteamSession,
        capabilities: &str,
    ) -> Self {
        let auto_join = crate::session_autojoin(&[], Some(&session));
        Self::start(capabilities, session, auto_join).await
    }

    async fn start(capabilities: &str, session: SledteamSession, auto_join: Vec<ChanName>) -> Self {
        let listener = TcpListener::bind((SERV, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (input, rcv_input) = mpsc::channel(10);
        let (tui, input_events) = TUI::run_test(
            WIDTH,
            HEIGHT,
            tokio_stream::StreamExt::map(
                tokio_stream::wrappers::ReceiverStream::new(rcv_input),
                Ok,
            ),
        );
        let logs = std::env::temp_dir().join(format!("tiny-playback-{}", ulid::Ulid::new()));
        let logger = Logger::new(logs.clone(), Box::new(|error| panic!("{error}"))).unwrap();
        logger.new_server_tab("mentions");
        let mut ui = UI::new(tui.clone(), Some(logger), session);
        ui.bind_managed_server(SERV);
        ui.new_server_tab(SERV, None);
        let (client, events) = crate::managed_connection::connect(ServerInfo {
            addr: SERV.to_owned(),
            port,
            tls: false,
            pass: None,
            user: None,
            realname: "Tiny test".to_owned(),
            nicks: vec![ME.to_owned()],
            auto_join,
            nickserv_ident: None,
            sasl_auth: None,
        });
        tokio::task::spawn_local(conn::task(events, ui.clone(), Box::new(client.clone())));
        tokio::task::spawn_local(crate::ui::task(
            crate::config::Defaults {
                nicks: vec![ME.into()],
                realname: "Tiny test".into(),
                join: Vec::new(),
                tls: false,
            },
            ui.clone(),
            vec![client.clone()],
            input_events,
        ));
        let (stream, _) = listener.accept().await.unwrap();
        let (read, write) = stream.into_split();
        let mut fixture = Self {
            ui,
            tui,
            client,
            listener,
            read: BufReader::new(read).lines(),
            write,
            input,
            logs,
        };
        fixture.register(capabilities).await;
        fixture
    }

    async fn register(&mut self, capabilities: &str) {
        assert_eq!(self.until(|_| true).await, "CAP LS 302");
        self.send(&[format!(
            ":test CAP * LS :sledteam/musher message-tags {capabilities}"
        )])
        .await;
        let nick = self
            .until(|_| true)
            .await
            .strip_prefix("NICK ")
            .unwrap()
            .to_owned();
        assert_eq!(
            self.until(|_| true).await,
            format!("USER {nick} 8 * :Tiny test")
        );
        let request = self.until(|_| true).await;
        let caps = request.strip_prefix("CAP REQ :").unwrap();
        for required in ["sledteam/musher", "message-tags"] {
            assert!(
                caps.split_whitespace().any(|cap| cap == required),
                "{request}"
            );
        }
        self.send(&[format!(":test CAP * ACK :{caps}")]).await;
        assert_eq!(self.until(|_| true).await, "CAP END");
        self.send(&[format!(":test 001 {nick} :Welcome")]).await;
        wait_for(|| self.client.is_nick_accepted()).await;
        assert_eq!(self.client.get_nick(), nick);
    }

    pub(crate) async fn reconnect(&mut self, capabilities: &str) {
        self.write.shutdown().await.unwrap();
        self.client.reconnect(None);
        let (stream, _) = timeout(WAIT, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        let (read, write) = stream.into_split();
        self.read = BufReader::new(read).lines();
        self.write = write;
        self.register(capabilities).await;
    }

    pub(crate) fn nick(&self) -> String {
        self.client.get_nick()
    }

    pub(crate) async fn until(&mut self, predicate: impl Fn(&str) -> bool) -> String {
        self.read_until(predicate, false).await
    }

    pub(crate) async fn read_until(
        &mut self,
        predicate: impl Fn(&str) -> bool,
        include_catalogue: bool,
    ) -> String {
        timeout(WAIT, async {
            loop {
                let line = self.read.next_line().await.unwrap().unwrap();
                if (include_catalogue || !line.contains(r#""command":"context commands""#))
                    && predicate(&line)
                {
                    return line;
                }
            }
        })
        .await
        .expect("expected IRC command")
    }

    pub(crate) async fn send(&mut self, lines: &[impl AsRef<str>]) {
        for line in lines {
            self.write
                .write_all(format!("{}\r\n", line.as_ref()).as_bytes())
                .await
                .unwrap();
        }
    }

    pub(crate) async fn join(&mut self, channel: &str) {
        self.send(&[format!(":{}!u@h JOIN {channel}", self.nick())])
            .await;
    }

    pub(crate) async fn expect_history(&mut self, channel: &str) {
        let request = self.until(|line| line.starts_with("CHATHISTORY ")).await;
        assert_eq!(request, format!("CHATHISTORY LATEST {channel} * 20"));
    }

    async fn expect_before(&mut self, channel: &str, id: &str) {
        let request = self.until(|line| line.starts_with("CHATHISTORY ")).await;
        assert_eq!(
            request,
            format!("CHATHISTORY BEFORE {channel} msgid={id} 20")
        );
    }

    pub(crate) async fn scroll(&self, key: term_input::Key) {
        self.input.send(term_input::Event::Key(key)).await.unwrap();
    }

    pub(crate) async fn expect_no_history(&mut self) {
        self.send(&["PING :barrier"]).await;
        let next = self
            .until(|line| line.starts_with("CHATHISTORY ") || line == "PONG barrier")
            .await;
        assert_eq!(next, "PONG barrier");
    }

    fn focus(&self, channel: &str) {
        self.ui.focus_chan_tab(SERV, ChanNameRef::new(channel));
        self.ui.draw();
    }

    pub(crate) fn screen(&self) -> String {
        buffer_str(&self.tui.get_front_buffer(), WIDTH, HEIGHT)
    }

    fn cursor(&self, channel: &str) -> Option<HistoryCursor> {
        self.tui.history_cursor(SERV, ChanNameRef::new(channel))
    }

    fn log(&self, tab: &str) -> String {
        let file = if tab == "mentions" {
            "mentions.txt".to_owned()
        } else {
            format!("{SERV}_{}.txt", ChanNameRef::new(tab).normalized())
        };
        std::fs::read_to_string(self.logs.join(file)).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.client.quit(None);
        let _ = std::fs::remove_dir_all(&self.logs);
    }
}

pub(crate) fn run(test: impl Future<Output = ()>) {
    run_with_timeout(WAIT * 3, test);
}

pub(crate) fn run_with_timeout(deadline: Duration, test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new()
        .block_on(&runtime, async { timeout(deadline, test).await })
        .unwrap();
}

pub(crate) async fn wait_for(predicate: impl Fn() -> bool) {
    timeout(WAIT, async {
        while !predicate() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("expected Tiny state");
}

#[test]
fn history_playback_routes_to_tabs_and_merges_live_utterances() {
    run(async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        fixture.join(A).await;
        fixture.expect_history(A).await;

        wait_for(|| fixture.client.is_nick_accepted()).await;
        joins::join_background(&fixture.client, &fixture.ui, &B[1..]);
        fixture.until(|line| line == format!("JOIN {B}")).await;
        fixture.join(B).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(B))).await;
        fixture.expect_no_history().await;
        assert!(
            matches!(fixture.ui.current_tab(), Some(MsgSource::Chan { chan, .. }) if chan == ChanName::new(A.into()))
        );

        let live =
            format!("@msgid={LAST};time=2024-05-10T12:04:00.123Z :live!u@h PRIVMSG {A} :live-tail");
        fixture.send(&[
            format!(":test BATCH +a chathistory {A}"),
            format!("@batch=a;msgid={FIRST};time=2024-05-10T12:01:00.123Z;sledteam/role-name=recorded\\sname :{PEER}!u@h PRIVMSG {A} :same words"),
            format!("@batch=a;msgid={OVERLAP};time=2024-05-10T12:02:00.456Z;sledteam/role-name=recorded\\sname :{PEER}!u@h PRIVMSG {A} :same words"),
            format!("@msgid={OVERLAP};time=2024-05-10T12:02:00.456Z :{PEER}!u@h PRIVMSG {A} :same words"),
            format!("@batch=a;msgid={MULTILINE};time=2024-05-10T12:03:00.789Z :retired!u@h BATCH +m draft/multiline {A}"),
            format!("@batch=m :retired!u@h PRIVMSG {A} :  wrap"),
            format!("@msgid={MIDDLE};time=2024-05-10T12:02:30.000Z :live!u@h PRIVMSG {A} :live-middle"),
            live.clone(),
            format!("@batch=m;draft/multiline-concat :retired!u@h PRIVMSG {A} :ped  "),
            format!("@batch=m :retired!u@h PRIVMSG {A} :"),
            format!("@batch=m :retired!u@h PRIVMSG {A} :{ME} historical mention", ME = fixture.nick()),
            format!("@batch=m :retired!u@h PRIVMSG {A} :"),
            "@batch=a :test BATCH -m".to_owned(),
            format!("@batch=a :ghost!u@h JOIN {A}"),
        ]).await;
        wait_for(|| fixture.screen().contains("live-tail")).await;
        assert!(fixture.cursor(A).is_none());
        assert!(!fixture.screen().contains("historical mention"));

        fixture
            .input
            .send(term_input::Event::String("/switch Beta".into()))
            .await
            .unwrap();
        fixture
            .input
            .send(term_input::Event::Key(term_input::Key::Char('\r')))
            .await
            .unwrap();
        fixture.expect_history(B).await;
        fixture.send(&[
            format!("@draft/chathistory-end :test BATCH +b chathistory {B}"),
            format!("@batch=b;msgid={FIRST};time=2024-05-10T12:01:00.123Z :external!u@h PRIVMSG {B} :beta-only"),
            ":test BATCH -a".to_owned(),
            ":test BATCH -b".to_owned(),
        ]).await;
        wait_for(|| fixture.cursor(A).is_some() && fixture.cursor(B).is_some()).await;
        assert_eq!(
            fixture.cursor(A),
            Some(HistoryCursor {
                oldest_id: Some(FIRST.into()),
                exhausted: false
            })
        );
        assert_eq!(
            fixture.cursor(B),
            Some(HistoryCursor {
                oldest_id: Some(FIRST.into()),
                exhausted: true
            })
        );
        let screen = fixture.screen();
        assert!(
            screen.contains("beta-only") && !screen.contains("same words"),
            "{screen}"
        );

        fixture.focus(A);
        fixture.send(&[format!("@msgid={MULTILINE};time=2024-05-10T12:03:00.789Z :retired!u@h PRIVMSG {A} :late-duplicate"), live]).await;
        fixture.expect_no_history().await;
        let screen = fixture.screen();
        let first_time = crate::history::server_time("2024-05-10T12:01:00.123Z").unwrap();
        assert_eq!(first_time.nanosecond(), 123_000_000);
        let stamp = first_time
            .format(time::macros::format_description!("[hour]:[minute]"))
            .unwrap();
        assert!(
            screen.contains(&format!("{stamp} recorded name: same words")),
            "{screen}"
        );
        assert_eq!(
            screen.matches("recorded name: same words").count(),
            2,
            "{screen}"
        );
        assert_eq!(screen.matches("live-tail").count(), 1, "{screen}");
        let historical_mention = format!("{ME} historical mention", ME = fixture.nick());
        let positions = [
            "same words",
            "live-middle",
            "  wrapped  ",
            &historical_mention,
            "live-tail",
        ]
        .map(|word| screen.find(word).unwrap());
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{screen}"
        );
        let rows: Vec<_> = screen.lines().collect();
        let wrap = rows
            .iter()
            .position(|row| row.starts_with("  wrapped  "))
            .unwrap();
        assert!(rows[wrap + 1].trim().is_empty());
        assert!(rows[wrap + 2].starts_with(&historical_mention));
        assert!(rows[wrap + 3].trim().is_empty());
        for absent in ["beta-only", "ghost", "late-duplicate", "current name"] {
            assert!(!screen.contains(absent), "{screen}");
        }

        let log = fixture.log(A);
        assert!(
            !log.contains("live-tail")
                && !log.contains("same words")
                && !log.contains("historical mention")
        );
        assert!(!fixture.log("mentions").contains("historical mention"));

        fixture.focus(B);
        fixture.focus(A);
        fixture.expect_no_history().await;
        assert!(fixture.screen().contains("recorded name: same words"));
    });
}

#[test]
fn history_failure_and_incomplete_batches_are_quiet() {
    run(async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        fixture.join(UNKNOWN).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(UNKNOWN))).await;
        fixture.expect_no_history().await;

        fixture.join(A).await;
        fixture.expect_history(A).await;
        fixture.send(&[
            format!(":test FAIL CHATHISTORY TEMPORARILY_UNAVAILABLE LATEST {A} :history failed"),
            format!(":test BATCH +late chathistory {A}"),
            format!("@batch=late;msgid={FIRST};time=2024-05-10T12:01:00.123Z :old!u@h PRIVMSG {A} :late playback"),
            ":test BATCH -late".into(),
            format!(":live!u@h PRIVMSG {A} :conversation continues"),
        ]).await;
        wait_for(|| fixture.screen().contains("conversation continues")).await;
        assert!(fixture.cursor(A).is_none());
        assert!(!fixture.screen().contains("history failed"));
        assert!(!fixture.screen().contains("late playback"));

        fixture.join(B).await;
        fixture.expect_history(B).await;
        fixture.send(&[
            format!(":test BATCH +partial chathistory {B}"),
            format!("@batch=partial;msgid={FIRST};time=2024-05-10T12:01:00.123Z :old!u@h PRIVMSG {B} :discard this page"),
            format!("@batch=partial;msgid={MULTILINE};time=2024-05-10T12:03:00.789Z :old!u@h BATCH +unfinished draft/multiline {B}"),
            ":test BATCH -partial".into(),
            format!("@batch=unfinished :old!u@h PRIVMSG {B} :stray fragment"),
            "@batch=partial :test BATCH -unfinished".into(),
            format!(":live!u@h PRIVMSG {B} :live after partial batch"),
        ]).await;
        wait_for(|| fixture.screen().contains("live after partial batch")).await;
        assert!(fixture.cursor(B).is_none());
        assert!(!fixture.screen().contains("discard this page"));
        assert!(!fixture.screen().contains("stray fragment"));
    });
}

#[test]
fn history_requires_capabilities_on_managed_and_ordinary_channels() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        fixture.expect_no_history().await;
        fixture.join("#ordinary").await;
        wait_for(|| {
            fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new("#ordinary"))
        })
        .await;
        fixture.expect_no_history().await;
        fixture
            .send(&[":someone!u@h PRIVMSG #ordinary :ordinary chat"])
            .await;
        wait_for(|| fixture.screen().contains("ordinary chat")).await;
        assert!(fixture.log("#ordinary").contains("ordinary chat"));
    });
}

#[test]
fn progressive_history_anchors_rows_and_retries_from_the_last_complete_page() {
    run(async {
        use term_input::Key;
        const OLDER: &str = "01J0000000000000000000000A";
        const FINAL: &str = "01J00000000000000000000009";
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        fixture.join(A).await;
        fixture.expect_history(A).await;
        let mut seed = vec![format!(":test BATCH +seed chathistory {A}")];
        for i in 0..16 {
            let id = if i == 0 {
                FIRST.to_owned()
            } else {
                format!("01J00000000000000000002{i:03}")
            };
            seed.push(format!("@batch=seed;msgid={id};time=2024-05-10T12:01:{i:02}Z :old!u@h PRIVMSG {A} :seed-{i:02} {}", "wrapped ".repeat(16)));
        }
        seed.push(":test BATCH -seed".into());
        fixture.send(&seed).await;
        wait_for(|| fixture.cursor(A).is_some()).await;

        fixture.scroll(Key::Home).await;
        fixture.expect_before(A, FIRST).await;
        let pinned = fixture.screen();
        assert!(pinned.contains("seed-00") && pinned.contains("wrapped"));
        fixture.scroll(Key::MouseWheelUp).await;
        fixture.send(&[
            format!(":test BATCH +older chathistory {A}"),
            format!("@batch=older;msgid={OLDER};time=2024-05-10T12:09:00Z :old!u@h BATCH +nested draft/multiline {A}"),
            format!("@batch=nested :old!u@h PRIVMSG {A} :older-line-one"),
            format!("@batch=nested :old!u@h PRIVMSG {A} :older-line-two"),
            format!("@msgid={LAST};time=2024-05-10T12:20:00Z :live!u@h PRIVMSG {A} :arrived while browsing {}", "live-wrap ".repeat(18)),
        ]).await;
        wait_for(|| {
            fixture
                .ui
                .has_channel_message(SERV, ChanNameRef::new(A), LAST)
        })
        .await;
        assert_eq!(fixture.screen(), pinned);
        fixture.expect_no_history().await;
        fixture
            .send(&["@batch=older :test BATCH -nested", ":test BATCH -older"])
            .await;
        wait_for(|| fixture.cursor(A).unwrap().oldest_id.as_deref() == Some(OLDER)).await;
        assert_eq!(fixture.screen(), pinned);

        fixture.scroll(Key::PageUp).await;
        fixture.expect_before(A, OLDER).await;
        wait_for(|| fixture.screen().contains("older-line-two")).await;
        assert!(fixture.screen().contains("older-line-one"));
        fixture.join(B).await;
        fixture.expect_history(B).await;
        fixture
            .send(&[
                format!("@draft/chathistory-end :test BATCH +beta chathistory {B}"),
                ":test BATCH -beta".into(),
                format!(":test FAIL CHATHISTORY TEMPORARILY_UNAVAILABLE BEFORE {A} :try again"),
                format!(":live!u@h PRIVMSG {B} :beta ready"),
            ])
            .await;
        wait_for(|| fixture.screen().contains("beta ready")).await;
        assert_eq!(fixture.cursor(A).unwrap().oldest_id.as_deref(), Some(OLDER));
        assert!(fixture.cursor(B).unwrap().exhausted);

        fixture.focus(A);
        fixture.scroll(Key::MouseWheelUp).await;
        fixture.expect_before(A, OLDER).await;
        fixture.send(&[
            format!(":test BATCH +bad chathistory {A}"),
            format!("@batch=bad;msgid={FINAL};time=2024-05-10T12:00:00Z :old!u@h BATCH +incomplete draft/multiline {A}"),
            ":test BATCH -bad".into(),
            format!("@msgid={MIDDLE} :live!u@h PRIVMSG {B} :partial processed"),
        ]).await;
        wait_for(|| {
            fixture
                .ui
                .has_channel_message(SERV, ChanNameRef::new(B), MIDDLE)
        })
        .await;
        fixture.scroll(Key::MouseWheelUp).await;
        fixture.expect_before(A, OLDER).await;

        let mut final_page = vec![format!(
            "@draft/chathistory-end :test BATCH +final chathistory {A}"
        )];
        for i in 0..20 {
            let id = if i == 0 {
                FINAL.to_owned()
            } else {
                format!("01J00000000000000000001{i:03}")
            };
            final_page.push(format!("@batch=final;msgid={id};time=2024-05-10T12:00:{i:02}Z :old!u@h PRIVMSG {A} :final-{i:02}"));
        }
        final_page.push(":test BATCH -final".into());
        fixture.send(&final_page).await;
        wait_for(|| fixture.cursor(A).unwrap().exhausted).await;
        fixture.scroll(Key::Home).await;
        wait_for(|| fixture.screen().contains("final-00")).await;
        fixture.expect_no_history().await;
        assert_eq!(fixture.cursor(A).unwrap().oldest_id.as_deref(), Some(FINAL));
    });
}
