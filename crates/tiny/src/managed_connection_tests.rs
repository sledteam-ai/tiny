//! Exercise managed registration and reconnect against a loopback IRC peer.

use libtiny_client::{Client, Event, ServerInfo};
use libtiny_common::{ChanName, ChanNameRef, MsgSource};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

use crate::{
    history_tests::{CAPABILITIES, Fixture, ME, SERV, WIDTH, run, wait_for},
    managed_connection,
    sledteam_session::SledteamSession,
};

const REQUIRED: &str = "message-tags sledteam/musher";
const A: &str = "#01J00000000000000000000001";
const B: &str = "#01J00000000000000000000002";
const REFUSAL: &str = "Terrain channel already has a musher connection";
const BEFORE_RECONNECT: &str = "01J00000000000000000000046";
const WHILE_DISCONNECTED: &str = "01J00000000000000000000047";

fn server_info(listener: &TcpListener) -> ServerInfo {
    ServerInfo {
        addr: SERV.into(),
        port: listener.local_addr().unwrap().port(),
        tls: false,
        pass: None,
        user: None,
        realname: "Tiny test".into(),
        nicks: vec!["ordinary-nick".into()],
        auto_join: vec![ChanNameRef::new(A).to_owned()],
        nickserv_ident: None,
        sasl_auth: None,
    }
}

fn assert_connection_nick(nick: &str) {
    assert!(nick.len() <= 32);
    let id = nick.strip_prefix("tiny-").unwrap();
    assert!(crate::sledteam_session::is_canonical_ulid(id));
}

#[test]
fn managed_registration_rejects_missing_refused_and_unacknowledged_capabilities() {
    run(async {
        for (advertised, reply, expected) in [
            (
                "message-tags",
                "",
                "does not advertise required IRC capability sledteam/musher",
            ),
            (
                "sledteam/musher",
                "",
                "does not advertise required IRC capability message-tags",
            ),
            (REQUIRED, "NAK", "refused IRC registration capabilities"),
            (
                REQUIRED,
                "partial",
                "did not acknowledge required IRC capability sledteam/musher",
            ),
            (
                REQUIRED,
                "welcome",
                "without acknowledging the required capabilities",
            ),
        ] {
            let listener = TcpListener::bind((SERV, 0)).await.unwrap();
            let (mut client, mut events) = managed_connection::connect(server_info(&listener));
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            assert_eq!(
                lines.next_line().await.unwrap().as_deref(),
                Some("CAP LS 302")
            );
            write
                .write_all(format!(":test CAP * LS :{advertised}\r\n").as_bytes())
                .await
                .unwrap();
            if !reply.is_empty() {
                let nick = lines.next_line().await.unwrap().unwrap();
                let nick = nick.strip_prefix("NICK ").unwrap();
                assert_connection_nick(nick);
                assert!(
                    lines
                        .next_line()
                        .await
                        .unwrap()
                        .unwrap()
                        .starts_with("USER ")
                );
                assert_eq!(
                    lines.next_line().await.unwrap().unwrap(),
                    format!("CAP REQ :{REQUIRED}")
                );
                let response = match reply {
                    "NAK" => format!(":test CAP * NAK :{REQUIRED}"),
                    "partial" => ":test CAP * ACK :message-tags".into(),
                    "welcome" => format!(":test 001 {nick} :Welcome"),
                    _ => unreachable!(),
                };
                write
                    .write_all(format!("{response}\r\n").as_bytes())
                    .await
                    .unwrap();
            }
            loop {
                match events.recv().await.unwrap() {
                    Event::RegistrationFailed(reason) => {
                        assert!(reason.contains(expected), "{reason}");
                        break;
                    }
                    Event::Connected => panic!("registered without required capabilities"),
                    _ => {}
                }
            }
            assert_eq!(
                lines.next_line().await.unwrap(),
                None,
                "sent after registration failed"
            );
            assert!(!client.is_nick_accepted());
            // The client can still accept an explicit command after a failure.
            client.quit(None);
        }
    });
}

#[test]
fn ordinary_registration_does_not_request_sledteam_capability() {
    run(async {
        let listener = TcpListener::bind((SERV, 0)).await.unwrap();
        let (mut client, mut events) = Client::new(server_info(&listener));
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        assert_eq!(
            lines.next_line().await.unwrap().as_deref(),
            Some("CAP LS 302")
        );
        assert_eq!(
            lines.next_line().await.unwrap().as_deref(),
            Some("NICK ordinary-nick")
        );
        assert!(
            lines
                .next_line()
                .await
                .unwrap()
                .unwrap()
                .starts_with("USER ")
        );
        write
            .write_all(format!(":test CAP * LS :{REQUIRED}\r\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(
            lines.next_line().await.unwrap().as_deref(),
            Some("CAP REQ :message-tags")
        );
        write
            .write_all(b":test CAP * ACK :message-tags\r\n")
            .await
            .unwrap();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("CAP END"));
        write
            .write_all(
                b":test 001 ordinary-nick :Welcome\r\n:test 376 ordinary-nick :End of MOTD\r\n",
            )
            .await
            .unwrap();
        while !matches!(events.recv().await.unwrap(), Event::Connected) {}
        assert_eq!(
            lines.next_line().await.unwrap().unwrap(),
            format!("JOIN {A}")
        );
        client.quit(None);
    });
}

#[test]
fn managed_collision_tries_a_new_address_before_autojoin() {
    run(async {
        let listener = TcpListener::bind((SERV, 0)).await.unwrap();
        let (mut client, mut events) = managed_connection::connect(server_info(&listener));
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        assert_eq!(
            lines.next_line().await.unwrap().as_deref(),
            Some("CAP LS 302")
        );
        write
            .write_all(b":test CAP * LS * :message-tags\r\n:test CAP * LS :sledteam/musher\r\n")
            .await
            .unwrap();
        let nick = lines.next_line().await.unwrap().unwrap();
        let nick = nick.strip_prefix("NICK ").unwrap();
        assert_connection_nick(nick);
        assert!(
            lines
                .next_line()
                .await
                .unwrap()
                .unwrap()
                .starts_with("USER ")
        );
        assert_eq!(
            lines.next_line().await.unwrap().unwrap(),
            format!("CAP REQ :{REQUIRED}")
        );
        write
            .write_all(format!(":test 433 * {nick} :Nickname already in use\r\n").as_bytes())
            .await
            .unwrap();
        let retry = lines.next_line().await.unwrap().unwrap();
        let retry = retry.strip_prefix("NICK ").unwrap();
        assert_connection_nick(retry);
        assert_ne!(retry, nick);
        write
            .write_all(format!(":test CAP * ACK :{REQUIRED}\r\n").as_bytes())
            .await
            .unwrap();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("CAP END"));
        write
            .write_all(
                format!(":test 001 {retry} :Welcome\r\n:test 376 {retry} :End of MOTD\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        while !matches!(events.recv().await.unwrap(), Event::Connected) {}
        assert_eq!(client.get_nick(), retry);
        assert_eq!(
            lines.next_line().await.unwrap().unwrap(),
            format!("JOIN {A}")
        );
        client.quit(None);
    });
}

async fn command(fixture: &Fixture, command: &str) {
    for ch in command.chars() {
        fixture.scroll(term_input::Key::Char(ch)).await;
    }
    fixture.scroll(term_input::Key::Char('\r')).await;
}

async fn refuse(fixture: &mut Fixture, channel: &str) {
    let label = fixture.ui.display_channel(SERV, ChanNameRef::new(channel));
    fixture
        .send(&[format!(
            ":vocal 471 {} {channel} :{REFUSAL}",
            fixture.nick()
        )])
        .await;
    wait_for(|| {
        fixture
            .screen()
            .contains(&format!("Could not join {label}: {REFUSAL}"))
    })
    .await;
    fixture.expect_no_history().await;
    assert!(!fixture.ui.joins.is_joined(SERV, ChanNameRef::new(channel)));
}

#[test]
fn startup_direct_join_and_reconnect_handle_exclusive_membership() {
    run(async {
        let session = SledteamSession::parse(
            &json!({
                "schema_version": 2, "musher_nick": ME, "participants": {ME: "operator"},
                "terrain": [
                    {"channel": A, "kind": "trail", "label": "Alpha"},
                    {"channel": B, "kind": "span", "label": "Beta"}
                ]
            })
            .to_string(),
        )
        .unwrap();
        let mut fixture = Fixture::connect_with_autojoin(session, CAPABILITIES).await;
        let other = Fixture::connect("").await;
        let first_nick = fixture.nick();
        assert_connection_nick(&first_nick);
        assert_connection_nick(&other.nick());
        assert_ne!(first_nick, other.nick());

        fixture
            .send(&[format!(":test 376 {first_nick} :End of MOTD")])
            .await;
        assert_eq!(fixture.until(|_| true).await, format!("JOIN {A},{B}"));
        refuse(&mut fixture, B).await;
        assert!(matches!(
            fixture.ui.current_tab(),
            Some(MsgSource::Serv { .. })
        ));
        assert!(!fixture.screen().lines().last().unwrap().contains("Beta"));
        fixture.join(A).await;
        fixture.expect_history(A).await;
        let earlier = format!(
            "@batch=page;msgid={BEFORE_RECONNECT};time=2024-05-10T12:00:00Z;sledteam/role-name=musher :{ME}!u@h PRIVMSG {A} :before reconnect"
        );
        fixture
            .send(&[
                format!(":test BATCH +page chathistory {A}"),
                earlier.clone(),
                "BATCH -page".into(),
            ])
            .await;
        wait_for(|| fixture.screen().contains("before reconnect")).await;

        command(&fixture, &format!("/join {B}")).await;
        assert_eq!(fixture.until(|_| true).await, format!("JOIN {B}"));
        refuse(&mut fixture, B).await;
        assert!(fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A)));
        assert!(!fixture.screen().lines().last().unwrap().contains("Beta"));

        fixture.reconnect(CAPABILITIES).await;
        let new_nick = fixture.nick();
        assert_connection_nick(&new_nick);
        assert_ne!(new_nick, first_nick);
        fixture
            .send(&[format!(":test 376 {new_nick} :End of MOTD")])
            .await;
        assert_eq!(fixture.until(|_| true).await, format!("JOIN {A}"));
        refuse(&mut fixture, A).await;
        command(&fixture, &format!("/join {A}")).await;
        assert_eq!(fixture.until(|_| true).await, format!("JOIN {A}"));
        fixture.join(A).await;
        fixture.expect_history(A).await;
        assert!(fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A)));
        fixture.send(&[
            format!(":test BATCH +page chathistory {A}"),
            earlier,
            format!("@batch=page;msgid={WHILE_DISCONNECTED};time=2024-05-10T12:01:00Z;sledteam/role-name=musher :{ME}!u@h PRIVMSG {A} :while disconnected"),
            "BATCH -page".into(),
        ]).await;
        wait_for(|| fixture.screen().contains("operator: while disconnected")).await;
        assert_eq!(fixture.screen().matches("before reconnect").count(), 1);
    });
}

#[test]
fn sledserv_correlates_to_origin_and_ignores_the_previous_address() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        let old_nick = fixture.nick();
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        command(&fixture, "/trail list").await;
        let old_request = fixture.until(|_| true).await;
        let request_prefix = format!("@+sledteam/origin={} PRIVMSG SledServ :", &A[1..]);
        assert!(old_request.starts_with(&request_prefix));
        fixture.reconnect("").await;
        assert_ne!(fixture.nick(), old_nick);
        wait_for(|| fixture.ui.pending_sledserv_origins().is_empty()).await;
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        let invocation = MsgSource::Chan {
            serv: SERV.into(),
            chan: ChanName::new(A.into()),
        };
        fixture.join(B).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(B))).await;
        fixture.ui.focus_chan_tab(SERV, ChanNameRef::new(B));
        crate::cmd::sledteam::send_request(
            &fixture.ui,
            &fixture.client,
            invocation,
            "trail list",
            false,
        );
        let line = fixture.until(|_| true).await;
        assert!(line.len() + 2 <= 512);
        let request: Value =
            serde_json::from_str(line.strip_prefix(&request_prefix).unwrap()).unwrap();
        assert_ne!(line, old_request);
        assert_eq!(request["origin"], &A[1..]);
        let packet = |text| {
            json!({
                "schema_version": 1, "request_id": request["request_id"],
                "command": "travel.trail.list", "status": "ok", "data": {"message": text}
            })
        };
        fixture
            .send(&[format!(
                ":SledServ!sled@localhost PRIVMSG {old_nick} :{}",
                packet("stale-address-result")
            )])
            .await;
        fixture.expect_no_history().await;
        assert_eq!(fixture.ui.pending_sledserv_origins().len(), 1);
        assert!(!fixture.ui.user_tab_exists(SERV, "SledServ"));
        fixture
            .send(&[format!(
                ":SledServ!sled@localhost PRIVMSG {} :{}",
                fixture.nick(),
                packet("addressed-result")
            )])
            .await;
        wait_for(|| fixture.ui.pending_sledserv_origins().is_empty()).await;
        assert!(!fixture.screen().contains("addressed-result"));
        fixture.ui.focus_chan_tab(SERV, ChanNameRef::new(A));
        fixture.ui.draw();
        wait_for(|| fixture.screen().contains("addressed-result")).await;
        assert!(!fixture.screen().contains("stale-address-result"));
    });
}

#[test]
fn managed_conversation_uses_role_tags_and_deduplicates_playback_overlap() {
    run(async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        fixture.join(A).await;
        fixture.expect_history(A).await;
        let nick = fixture.nick();
        let role = ME.strip_prefix("role-").unwrap();
        let bot = "01J000000000000000000000A1";
        let historical = "01J00000000000000000000040";
        let shared = "01J00000000000000000000041";
        let multiline = "01J00000000000000000000042";
        fixture.send(&[
            format!("@msgid={shared};sledteam/role={role} :first-wire!u@h PRIVMSG {A} :first live"),
            format!("@msgid={multiline};sledteam/role={role} :second-wire!u@h BATCH +m draft/multiline {A}"),
            format!("@batch=m;sledteam/role={bot} :second-wire!u@h PRIVMSG {A} :first line"),
            format!("@batch=m :second-wire!u@h PRIVMSG {A} :second line"),
            "BATCH -m".into(),
            format!("@sledteam/role={role} :{nick}!u@h PRIVMSG {A} :role-{bot}: own echo"),
            format!("@sledteam/role={bot} :bot-wire!u@h PRIVMSG {A} :bot reply"),
            format!(":{ME}!u@h PRIVMSG {A} :untagged"),
            format!("@sledteam/role=01J000000000000000000000AZ :Visitor!u@h PRIVMSG {A} :unknown role"),
            format!(":test BATCH +p chathistory {A}"),
            format!("@batch=p;msgid={historical};time=2024-05-10T12:00:00Z;sledteam/role-name=old :{ME}!u@h PRIVMSG {A} :role-{bot}: historical line"),
            format!("@batch=p;msgid={shared};time=2024-05-10T12:01:00Z;sledteam/role-name=old :{ME}!u@h PRIVMSG {A} :first live"),
            format!("@batch=p;msgid=01J00000000000000000000043;time=2024-05-10T12:02:00Z;sledteam/role-name=recorded\\sbot :role-{bot}!u@h PRIVMSG {A} :historical reply"),
            "BATCH -p".into(),
        ]).await;
        wait_for(|| fixture.screen().contains("historical line")).await;
        let screen = fixture.screen();
        for text in [
            "operator: first live",
            "operator:",
            "first line",
            "second line",
            "operator: current name: historical line",
            "operator: current name: own echo",
            "current name: bot reply",
            "Visitor: unknown role",
            &format!("{ME}: untagged"),
        ] {
            assert!(screen.contains(text), "{text} missing from {screen}");
        }
        let buffer = fixture.tui.get_front_buffer();
        for (utterance, color) in [
            ("operator: first live", 10),
            ("operator: current name: historical line", 10),
            ("current name: bot reply", 13),
            ("recorded bot: historical reply", 13),
        ] {
            let cells = buffer
                .cells
                .windows(utterance.chars().count())
                .find(|cells| cells.iter().map(|cell| cell.ch).eq(utterance.chars()))
                .unwrap_or_else(|| panic!("missing {utterance}"));
            assert_eq!(cells[0].fg, color | termbox_simple::TB_BOLD);
        }
        let prompt = buffer
            .cells
            .chunks_exact(usize::from(WIDTH))
            .find(|row| {
                row.iter()
                    .take(10)
                    .map(|cell| cell.ch)
                    .eq("operator: ".chars())
            })
            .expect("missing input prompt");
        assert!(
            prompt[..8]
                .iter()
                .all(|cell| cell.fg == 10 | termbox_simple::TB_BOLD)
        );
        assert_ne!(prompt[8].fg, prompt[0].fg);
        assert_eq!(screen.matches("first live").count(), 1);
        assert!(!screen.contains("first-wire"));
        assert!(!screen.contains("second-wire"));
    });
}

#[test]
fn managed_notices_stay_in_the_joined_channel_and_outside_history() {
    run(async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        for channel in [A, B] {
            fixture.join(channel).await;
            fixture.expect_history(channel).await;
        }
        let unavailable = "#01J00000000000000000000003";
        let bot = "role-01J000000000000000000000A1";
        let notice_id = "01J00000000000000000000045";
        let warning = "Warning: Conversation history unavailable.";
        fixture
            .send(&[
                format!("@msgid={notice_id} :{bot}!u@h NOTICE {A} :{warning}"),
                format!(":{bot}!u@h NOTICE {unavailable} :Warning: unavailable"),
                format!(":{bot}!u@h PRIVMSG {A} :ordinary reply"),
            ])
            .await;
        fixture.ui.focus_chan_tab(SERV, ChanNameRef::new(A));
        fixture.ui.draw();
        wait_for(|| fixture.screen().contains("ordinary reply")).await;
        let screen = fixture.screen();
        assert!(screen.contains(warning));
        assert!(screen.contains("current name: ordinary reply"));
        assert!(!screen.contains("current name: Warning"));
        assert!(
            !fixture
                .ui
                .has_channel_message(SERV, ChanNameRef::new(A), notice_id)
        );
        assert!(!fixture.ui.user_tab_exists(SERV, bot));
        assert!(
            !fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(unavailable))
        );
        assert!(!screen.lines().last().unwrap().contains(unavailable));

        fixture.ui.focus_chan_tab(SERV, ChanNameRef::new(B));
        fixture.ui.draw();
        wait_for(|| {
            matches!(fixture.ui.current_tab(), Some(MsgSource::Chan { chan, .. }) if *chan == *ChanNameRef::new(B))
        }).await;
        assert!(!fixture.screen().contains(warning));
        fixture.expect_no_history().await;
    });
}

#[test]
fn ordinary_channel_notices_keep_their_irc_speaker_label() {
    run(async {
        let fixture = Fixture::connect("").await;
        let ui = crate::ui::UI::new(fixture.tui.clone(), None, SledteamSession::default());
        crate::irc_chat::show(
            &ui,
            &fixture.client,
            Some(libtiny_wire::Pfx::Ambiguous("bot".into())),
            libtiny_wire::MsgTarget::Chan(ChanNameRef::new(A).to_owned()),
            "ordinary IRC notice",
            true,
            None,
            false,
            None,
            None,
            None,
        );
        ui.focus_chan_tab(SERV, ChanNameRef::new(A));
        ui.draw();
        wait_for(|| fixture.screen().contains("bot: ordinary IRC notice")).await;
    });
}

#[test]
fn tagged_fallback_keeps_all_fragments_under_one_musher_label() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(A).await;
        let role = ME.strip_prefix("role-").unwrap();
        let msgid = "01J00000000000000000000044";
        fixture
            .send(&[
                format!("@msgid={msgid};sledteam/role={role} :peer!u@h PRIVMSG {A} :fragment one"),
                format!("@msgid={msgid};sledteam/role={role} :peer!u@h PRIVMSG {A} :fragment two"),
            ])
            .await;
        wait_for(|| fixture.screen().contains("fragment two")).await;
        let screen = fixture.screen();
        assert!(screen.contains("operator: fragment one"));
        assert_eq!(screen.matches("operator: fragment").count(), 1);
        assert!(!screen.contains("peer:"));
    });
}

#[test]
fn forced_terrain_part_shows_reason_and_preserves_the_conversation() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
        fixture
            .send(&[format!(":peer!u@h PRIVMSG {A} :previous conversation")])
            .await;
        wait_for(|| fixture.screen().contains("previous conversation")).await;

        let reason = "Mushbot disconnected; Terrain conversation closed";
        fixture
            .send(&[format!(":{ME}!u@h PART {A} :{reason}", ME = fixture.nick())])
            .await;
        wait_for(|| fixture.screen().contains(reason)).await;
        assert!(fixture.screen().contains("previous conversation"));
        assert!(!fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A)));

        crate::joins::join_canonical(&fixture.client, &fixture.ui, SERV, &A[1..]);
        fixture.until(|line| line == format!("JOIN {A}")).await;
        fixture.join(A).await;
        wait_for(|| fixture.ui.joins.is_joined(SERV, ChanNameRef::new(A))).await;
    });
}
