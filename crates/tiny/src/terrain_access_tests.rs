//! Exercise /ets and JOIN through the application, terminal and loopback IRC transport.

use libtiny_client::Event;
use libtiny_common::{ChanNameRef, MsgSource};
use serde_json::{Value, json};
use term_input::{Arrow, Key};
use termbox_simple::TB_BOLD;

use crate::history_tests::{CAPABILITIES, Fixture, ME, SERV, WIDTH, run, wait_for};
use crate::sledteam_session::SledteamSession;

use super::INVENTORY_COMMAND;

const EXPEDITION: &str = "01J00000000000000000000020";
const OCCUPIED: &str = "01J00000000000000000000021";
const ORDINARY: &str = "01J00000000000000000000022";
const STANDALONE: &str = "01J00000000000000000000023";
const ACTIVE_SPAN: &str = "01J00000000000000000000024";
const SPAN: &str = "01J00000000000000000000025";
const REMOTE: &str = "01J00000000000000000000026";
const ENTER: Key = Key::Char('\r');
const UP: Key = Key::Arrow(Arrow::Up);
const DOWN: Key = Key::Arrow(Arrow::Down);
const LEFT: Key = Key::Arrow(Arrow::Left);
const RIGHT: Key = Key::Arrow(Arrow::Right);

fn inventory() -> Value {
    json!({
        "roots": [
            {"ulid": STANDALONE, "name": "Standalone", "children": []},
            {"ulid": EXPEDITION, "name": "Expedition", "channel_label": "camp", "children": [
                {"ulid": ORDINARY, "name": "Twin Trail", "children": []},
                {"ulid": OCCUPIED, "name": "Twin Trail", "children": [
                    {"ulid": ACTIVE_SPAN, "name": "Active Span", "children": []},
                    {"ulid": SPAN, "name": "Existing Span", "children": []}
                ]}
            ]}
        ],
        "occupied": [EXPEDITION, OCCUPIED]
    })
}

async fn keys(fixture: &Fixture, keys: &[Key]) {
    for key in keys {
        fixture.scroll(*key).await;
    }
}

async fn open_browser(fixture: &mut Fixture) {
    browse(fixture, inventory(), "Existing Span").await;
}

async fn browse(fixture: &mut Fixture, data: Value, visible_name: &str) {
    for ch in "/ets".chars() {
        fixture.scroll(Key::Char(ch)).await;
    }
    fixture.scroll(ENTER).await;
    let request = fixture.until(|_| true).await;
    let request: Value =
        serde_json::from_str(request.strip_prefix("PRIVMSG SledServ :").unwrap()).unwrap();
    assert_eq!(request["command"], "terrain browse");
    assert_eq!(request["origin"], Value::Null);
    let response = json!({
        "schema_version": 1,
        "request_id": request["request_id"],
        "command": INVENTORY_COMMAND,
        "status": "ok",
        "data": data
    });
    fixture
        .send(&[format!(
            ":SledServ!sled@localhost PRIVMSG {ME} :{response}",
            ME = fixture.nick()
        )])
        .await;
    wait_for(|| fixture.screen().contains(visible_name)).await;
}

fn channel(id: &str) -> String {
    format!("#{id}")
}

fn current(fixture: &Fixture, id: &str) -> bool {
    matches!(fixture.ui.current_tab(), Some(MsgSource::Chan { serv, chan })
        if serv == SERV && chan.as_ref() == ChanNameRef::new(&channel(id)))
}

// Read every outbound line, so an unexpected JOIN, PART or Terrain request fails the test.
async fn expect_quiet(fixture: &mut Fixture) {
    fixture.send(&["PING :terrain-test"]).await;
    assert_eq!(fixture.until(|_| true).await, "PONG terrain-test");
}

async fn expect_join(fixture: &mut Fixture, id: &str) {
    assert_eq!(
        fixture.until(|_| true).await,
        format!("JOIN {}", channel(id))
    );
}

fn tabs(fixture: &Fixture) -> String {
    fixture.screen().lines().last().unwrap().to_owned()
}

async fn expect_conversation(fixture: &Fixture, id: &str, label: &str) {
    wait_for(|| {
        current(fixture, id)
            && !fixture.screen().contains("Esc close")
            && tabs(fixture).contains(label)
    })
    .await;
    assert!(!tabs(fixture).contains(id));
    assert!(fixture.ui.is_terrain(SERV, ChanNameRef::new(&channel(id))));
}

fn assert_occupancy(fixture: &Fixture) {
    let buffer = fixture.tui.get_front_buffer();
    let rows = buffer.cells.chunks_exact(WIDTH as usize);
    let dialog_rows = rows.len() - 1;
    let bold: Vec<_> = rows
        .take(dialog_rows)
        .filter_map(|row| {
            let text: String = row.iter().map(|cell| cell.ch).collect();
            let index = text.find("Twin Trail")?;
            Some(row[text[..index].chars().count()].fg & TB_BOLD)
        })
        .collect();
    assert_eq!(bold, [TB_BOLD, 0]);
}

#[test]
fn opens_each_tract_by_id_and_keeps_other_conversations_and_occupancy() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        for id in [OCCUPIED, ACTIVE_SPAN] {
            fixture.join(&channel(id)).await;
            wait_for(|| current(&fixture, id)).await;
        }

        for (id, label, selection) in [
            (EXPEDITION, "camp", &[UP][..]),
            (ORDINARY, "Twin Trail", &[LEFT, DOWN][..]),
            (STANDALONE, "Standalone", &[DOWN, DOWN, DOWN, DOWN][..]),
            (SPAN, "Existing Span", &[DOWN, DOWN][..]),
        ] {
            open_browser(&mut fixture).await;
            let screen = fixture.screen();
            assert!(screen.contains("Enter open") && screen.contains("Esc close"));
            assert_occupancy(&fixture);
            keys(&fixture, selection).await;
            keys(&fixture, &[ENTER, ENTER]).await;
            expect_join(&mut fixture, id).await;
            wait_for(|| fixture.screen().contains("Opening conversation")).await;
            assert!(!current(&fixture, id));
            fixture.join(&channel(id)).await;
            expect_conversation(&fixture, id, label).await;
            expect_quiet(&mut fixture).await;
        }

        // This conversation was joined before its label was known.
        open_browser(&mut fixture).await;
        keys(&fixture, &[ENTER]).await;
        expect_conversation(&fixture, OCCUPIED, "Twin Trail").await;
        assert_eq!(tabs(&fixture).matches("Twin Trail").count(), 2);
        expect_quiet(&mut fixture).await;

        open_browser(&mut fixture).await;
        keys(&fixture, &[LEFT, DOWN, ENTER]).await;
        expect_conversation(&fixture, ORDINARY, "Twin Trail").await;
        expect_quiet(&mut fixture).await;
        keys(&fixture, &[Key::Char('x'), ENTER]).await;
        assert_eq!(
            fixture.until(|_| true).await,
            format!("PRIVMSG {} :x", channel(ORDINARY))
        );

        // Tab order also detects duplicate tabs and proves the original conversations survived.
        for id in [EXPEDITION, ACTIVE_SPAN, OCCUPIED] {
            fixture.scroll(Key::Ctrl('p')).await;
            wait_for(|| current(&fixture, id)).await;
        }
        for id in [ACTIVE_SPAN, EXPEDITION, ORDINARY, STANDALONE, SPAN] {
            fixture.scroll(Key::Ctrl('n')).await;
            wait_for(|| current(&fixture, id)).await;
        }

        open_browser(&mut fixture).await;
        assert_occupancy(&fixture);
        fixture.scroll(LEFT).await;
        wait_for(|| !fixture.screen().contains("Active Span")).await;
        fixture.scroll(RIGHT).await;
        wait_for(|| fixture.screen().contains("Active Span")).await;
        fixture.scroll(Key::Esc).await;
        wait_for(|| !fixture.screen().contains("Esc close")).await;
        assert!(current(&fixture, SPAN));
        expect_quiet(&mut fixture).await;
    });
}

#[test]
fn browser_preserves_first_run_and_restored_camp_when_opening_an_unoccupied_expedition() {
    run(async {
        for initial in [true, false] {
            let mut snapshot = json!({
                "schema_version": 2,
                "musher_nick": ME,
                "participants": {ME: "operator"},
                "terrain": [
                    {"channel": channel(EXPEDITION), "kind": "expedition", "label": "camp"},
                    {"channel": channel(OCCUPIED), "kind": "trail", "label": "Launch Trail"}
                ]
            });
            if initial {
                snapshot["initial_camp_hint"] = json!(channel(EXPEDITION));
            }
            let session = SledteamSession::parse(&snapshot.to_string()).unwrap();
            let mut fixture = Fixture::connect_with_autojoin(session, "").await;
            fixture
                .send(&[format!(":test 376 {ME} :End of MOTD", ME = fixture.nick())])
                .await;
            assert_eq!(
                fixture.until(|_| true).await,
                format!("JOIN {},{}", channel(EXPEDITION), channel(OCCUPIED))
            );
            for (id, label) in [(EXPEDITION, "camp"), (OCCUPIED, "Launch Trail")] {
                fixture.join(&channel(id)).await;
                expect_conversation(&fixture, id, label).await;
            }

            let data = json!({
                "roots": [
                    {"ulid": EXPEDITION, "name": "Anno", "channel_label": "camp", "children": [
                        {"ulid": OCCUPIED, "name": "Launch Trail", "children": []}
                    ]},
                    {"ulid": REMOTE, "name": "Remote Expedition", "children": null}
                ],
                "occupied": [EXPEDITION, OCCUPIED]
            });
            browse(&mut fixture, data.clone(), "Remote Expedition").await;
            keys(&fixture, &[UP, ENTER]).await;
            expect_conversation(&fixture, EXPEDITION, "camp").await;
            assert!(!tabs(&fixture).contains("Anno"));
            assert!(tabs(&fixture).contains("Launch Trail"));
            expect_quiet(&mut fixture).await;

            browse(&mut fixture, data, "Remote Expedition").await;
            keys(&fixture, &[DOWN, ENTER]).await;
            expect_join(&mut fixture, REMOTE).await;
            fixture.join(&channel(REMOTE)).await;
            expect_conversation(&fixture, REMOTE, "Remote Expedition").await;
            assert_eq!(tabs(&fixture).matches("camp").count(), 1);
            for (key, id, label) in [
                (Key::Ctrl('p'), OCCUPIED, "Launch Trail"),
                (Key::Ctrl('p'), EXPEDITION, "camp"),
                (Key::Ctrl('n'), OCCUPIED, "Launch Trail"),
                (Key::Ctrl('n'), REMOTE, "Remote Expedition"),
            ] {
                fixture.scroll(key).await;
                expect_conversation(&fixture, id, label).await;
                assert_eq!(tabs(&fixture).matches("camp").count(), 1);
            }
            expect_quiet(&mut fixture).await;
        }
    });
}

#[test]
fn rejection_escape_and_disconnect_cannot_activate_a_conversation() {
    run(async {
        let mut fixture = Fixture::connect(CAPABILITIES).await;
        fixture.join(&channel(OCCUPIED)).await;
        wait_for(|| current(&fixture, OCCUPIED)).await;
        open_browser(&mut fixture).await;
        keys(&fixture, &[UP, ENTER]).await;
        expect_join(&mut fixture, EXPEDITION).await;
        fixture
            .send(&[format!(
                ":test 471 {ME} #{} :Terrain channel already has a musher connection",
                EXPEDITION,
                ME = fixture.nick()
            )])
            .await;
        wait_for(|| fixture.screen().contains("already has a musher connection")).await;
        assert!(fixture.screen().contains("Esc close"));
        assert!(current(&fixture, OCCUPIED));
        assert_occupancy(&fixture);
        fixture.expect_no_history().await;
        assert!(
            !fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(EXPEDITION)))
        );

        fixture.scroll(ENTER).await;
        expect_join(&mut fixture, EXPEDITION).await;
        fixture.scroll(Key::Esc).await;
        wait_for(|| !fixture.screen().contains("Esc close")).await;
        open_browser(&mut fixture).await;
        fixture.join(&channel(EXPEDITION)).await;
        wait_for(|| {
            fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(EXPEDITION)))
        })
        .await;
        assert!(fixture.screen().contains("Esc close"));
        assert!(current(&fixture, OCCUPIED));

        keys(&fixture, &[LEFT, DOWN, ENTER]).await;
        expect_join(&mut fixture, ORDINARY).await;
        crate::conn::handle_conn_ev(&fixture.ui, &fixture.client, Event::Disconnected);
        wait_for(|| fixture.screen().contains("Vocal is disconnected.")).await;
        let mut line =
            format!(":{ME}!u@h JOIN #{}\r\n", ORDINARY, ME = fixture.nick()).into_bytes();
        let late = libtiny_wire::parse_irc_msg(&mut line).unwrap().unwrap();
        crate::conn::handle_conn_ev(&fixture.ui, &fixture.client, Event::Msg(late));
        assert!(current(&fixture, OCCUPIED));
        assert!(fixture.screen().contains("Esc close"));
        assert!(
            !fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(ORDINARY)))
        );
        fixture.scroll(Key::Esc).await;
        wait_for(|| !fixture.screen().contains("Esc close")).await;
        expect_quiet(&mut fixture).await;
    });
}

#[test]
fn dormant_span_is_browsable_but_refused_join_preserves_planning_conversation() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(OCCUPIED)).await;
        wait_for(|| current(&fixture, OCCUPIED)).await;
        let data = json!({
            "roots": [
                {"ulid": EXPEDITION, "name": "Expedition", "channel_label": "camp", "children": [
                    {"ulid": OCCUPIED, "name": "Current Trail", "children": []},
                    {"ulid": ORDINARY, "name": "Dormant Trail", "children": [
                        {"ulid": SPAN, "name": "Historical work", "children": []}
                    ]}
                ]}
            ],
            "occupied": [EXPEDITION, OCCUPIED]
        });

        browse(&mut fixture, data.clone(), "Dormant Trail").await;
        keys(&fixture, &[DOWN, ENTER]).await;
        expect_join(&mut fixture, ORDINARY).await;
        fixture.join(&channel(ORDINARY)).await;
        expect_conversation(&fixture, ORDINARY, "Dormant Trail").await;
        expect_quiet(&mut fixture).await;

        browse(&mut fixture, data, "Dormant Trail").await;
        keys(&fixture, &[DOWN, RIGHT, DOWN]).await;
        wait_for(|| fixture.screen().contains("Historical work")).await;
        fixture.scroll(ENTER).await;
        expect_join(&mut fixture, SPAN).await;
        fixture
            .send(&[format!(
                ":test 403 {ME} #{} :No such channel",
                SPAN,
                ME = fixture.nick()
            )])
            .await;
        wait_for(|| fixture.screen().contains("No such channel")).await;
        assert!(fixture.screen().contains("Historical work"));
        assert!(current(&fixture, ORDINARY));
        assert!(
            !fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(SPAN)))
        );
        expect_quiet(&mut fixture).await;
    });
}
