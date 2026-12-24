use libtiny_client::Event;
use libtiny_common::{ChanNameRef, MsgSource};
use serde_json::{Value, json};
use term_input::Key;

use crate::history_tests::{Fixture, SERV, run, run_with_timeout, wait_for};
use std::time::Duration;

const EXPEDITION: &str = "01J00000000000000000000010";
const TRAIL: &str = "01J00000000000000000000011";
const SPAN: &str = "01J00000000000000000000012";
const OTHER: &str = "01J00000000000000000000013";
const REQUEST_ID: &str = "01J00000000000000000000014";

fn channel(id: &str) -> String {
    format!("#{id}")
}

fn focused(fixture: &Fixture, id: &str) -> bool {
    matches!(
        fixture.ui.current_tab(),
        Some(MsgSource::Chan { serv, chan }) if serv == SERV && chan.as_ref() == ChanNameRef::new(&channel(id))
    )
}

async fn type_command(fixture: &Fixture, command: &str) {
    for key in command.chars().chain(['\r']) {
        fixture.scroll(Key::Char(key)).await;
    }
}

async fn invoke(fixture: &mut Fixture, origin: &str, command: &str) -> Value {
    wait_for(|| focused(fixture, origin)).await;
    type_command(fixture, &format!("/{command}")).await;
    let wire = fixture.until(|_| true).await;
    let prefix = format!("@+sledteam/origin={origin} PRIVMSG SledServ :");
    let request: Value = serde_json::from_str(wire.strip_prefix(&prefix).unwrap()).unwrap();
    assert_eq!(request["origin"], origin);
    assert_eq!(request["command"], command);
    request
}

fn response(request: &Value, kind: &str, parent_id: &str, id: &str, label: &str) -> Value {
    json!({
        "schema_version":1,"request_id":request["request_id"],"command":format!("travel.{kind}.hike"),
        "status":"ok","data":{
            "entity":{"kind":kind,"ulid":id,"name":label,"parent_id":parent_id},
            "membership":{"operation":"join","channel_ulid":id,"label":label}
        }
    })
}

async fn send_reply(fixture: &mut Fixture, sender: &str, reply: &Value) {
    fixture
        .send(&[format!(
            ":{sender}!sled@localhost PRIVMSG {} :{reply}",
            fixture.nick()
        )])
        .await;
}

async fn send_multiline(fixture: &mut Fixture, reply: &Value) {
    let text = reply.to_string();
    let (first, second) = text.split_at(text.floor_char_boundary(text.len() / 2));
    let nick = fixture.nick();
    fixture.send(&[
        format!(":SledServ!sled@localhost BATCH +hike draft/multiline {nick}"),
        format!("@batch=hike :SledServ!sled@localhost PRIVMSG {nick} :{first}"),
        format!("@batch=hike;draft/multiline-concat :SledServ!sled@localhost PRIVMSG {nick} :{second}"),
        ":SledServ!sled@localhost BATCH -hike".to_owned(),
    ]).await;
}

async fn quiet(fixture: &mut Fixture) {
    fixture.send(&["PING :hike-fence"]).await;
    assert_eq!(fixture.until(|_| true).await, "PONG hike-fence");
}

async fn expect_join(fixture: &mut Fixture, id: &str) {
    assert_eq!(fixture.until(|_| true).await, format!("JOIN #{id}"));
}

#[test]
fn both_hikes_send_native_join_only_on_the_invoking_connection_and_focus_after_confirmation() {
    run(async {
        let caps = "batch draft/multiline";
        let mut invoking = Fixture::connect(caps).await;
        let mut other = Fixture::connect(caps).await;
        invoking.join(&channel(EXPEDITION)).await;

        let request = invoke(&mut invoking, EXPEDITION, "hike North ridge").await;
        let trail = response(&request, "trail", EXPEDITION, TRAIL, "North ridge");
        send_reply(&mut other, "SledServ", &trail).await;
        quiet(&mut other).await;
        for (sender, field, wrong) in [
            ("someone", "command", json!("travel.trail.hike")),
            ("SledServ", "request_id", json!(OTHER)),
            ("SledServ", "command", json!("travel.hike")),
            ("SledServ", "command", json!("travel.trail.hike.unexpected")),
        ] {
            let mut invalid = trail.clone();
            invalid[field] = wrong;
            send_reply(&mut invoking, sender, &invalid).await;
            quiet(&mut invoking).await;
        }
        send_reply(&mut invoking, "SledServ", &trail).await;
        expect_join(&mut invoking, TRAIL).await;
        assert!(focused(&invoking, EXPEDITION));
        send_reply(&mut invoking, "SledServ", &trail).await;
        quiet(&mut invoking).await;
        invoking.join(&channel(TRAIL)).await;
        wait_for(|| focused(&invoking, TRAIL) && invoking.screen().contains("North ridge")).await;

        let request = invoke(&mut invoking, TRAIL, "hike Prepare notes").await;
        let mut span = response(&request, "span", TRAIL, SPAN, "Prepare notes");
        span["data"]["position"] = json!({"expedition_id":EXPEDITION,"trail_id":TRAIL});
        span["data"]["entity"]["effects"] = json!({
            "status":"degraded","stage":"paths","detail":"Workbench unavailable"
        });
        send_multiline(&mut invoking, &span).await;
        expect_join(&mut invoking, SPAN).await;
        wait_for(|| invoking.screen().contains("Workbench unavailable")).await;
        assert!(focused(&invoking, TRAIL));
        invoking.join(&channel(SPAN)).await;
        wait_for(|| focused(&invoking, SPAN) && invoking.screen().contains("Prepare notes")).await;
        quiet(&mut invoking).await;
        quiet(&mut other).await;
    });
}

#[test]
fn confirmed_access_respects_focus_changes_and_already_joined_channels() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(OTHER)).await;
        fixture.join(&channel(TRAIL)).await;
        let request = invoke(&mut fixture, TRAIL, "hike Prepare notes").await;

        // Switching away and back is still a deliberate focus change.
        for id in [OTHER, TRAIL] {
            fixture
                .ui
                .focus_chan_tab(SERV, ChanNameRef::new(&channel(id)));
            fixture.ui.draw();
        }
        let reply = response(&request, "span", TRAIL, SPAN, "Prepare notes");
        send_reply(&mut fixture, "SledServ", &reply).await;
        expect_join(&mut fixture, SPAN).await;
        fixture.join(&channel(SPAN)).await;
        wait_for(|| fixture.screen().contains("Joined Prepare notes.")).await;
        assert!(focused(&fixture, TRAIL));
        assert!(
            fixture
                .tui
                .chan_tab_exists(SERV, ChanNameRef::new(&channel(SPAN)))
        );

        let request = invoke(&mut fixture, TRAIL, "hike Prepare notes").await;
        let reply = response(&request, "span", TRAIL, SPAN, "Prepare notes");
        send_reply(&mut fixture, "SledServ", &reply).await;
        quiet(&mut fixture).await;
        wait_for(|| focused(&fixture, SPAN)).await;
    });
}

#[test]
fn invalid_instructions_refusal_and_partial_success_report_committed_state() {
    run(async {
        let mut fixture = Fixture::connect("batch draft/multiline").await;
        fixture.join(&channel(TRAIL)).await;
        let request = invoke(&mut fixture, TRAIL, "hike Prepare notes").await;
        let mut invalid = response(&request, "span", TRAIL, SPAN, "Prepare notes");
        invalid["data"]["membership"]["channel_ulid"] = json!(OTHER);
        send_reply(&mut fixture, "SledServ", &invalid).await;
        quiet(&mut fixture).await;
        wait_for(|| {
            let screen = fixture.screen();
            screen.contains("Established Span Prepare notes")
                && screen.contains("invalid access instruction")
        })
        .await;

        let request = invoke(&mut fixture, TRAIL, "hike Wrong kind").await;
        let mut wrong_entity = response(&request, "span", TRAIL, SPAN, "Wrong kind");
        wrong_entity["data"]["entity"]["kind"] = json!("trail");
        send_reply(&mut fixture, "SledServ", &wrong_entity).await;
        quiet(&mut fixture).await;
        wait_for(|| fixture.screen().contains("invalid establishment receipt")).await;

        let request = invoke(&mut fixture, TRAIL, "hike Work session").await;
        let reply = response(&request, "span", TRAIL, SPAN, "Work session");
        send_reply(&mut fixture, "SledServ", &reply).await;
        expect_join(&mut fixture, SPAN).await;
        fixture
            .send(&[format!(
                ":test 471 {} #{SPAN} :Terrain already occupied",
                fixture.nick()
            )])
            .await;
        wait_for(|| {
            let screen = fixture.screen();
            screen.contains("Established Span Work session")
                && screen.contains("access was refused")
        })
        .await;
        assert!(focused(&fixture, TRAIL));

        let request = invoke(&mut fixture, TRAIL, "hike Partial result").await;
        let failed = json!({
            "schema_version":1,"request_id":request["request_id"],"command":"travel.span.hike","status":"error",
            "error":{"code":"creation_unconfirmed","message":"Creation could not be confirmed. Check /ets.",
              "position":{"expedition_id":EXPEDITION,"trail_id":TRAIL,
                "effects":{"status":"degraded","stage":"paths","detail":"Position effects degraded"}}}
        });
        send_multiline(&mut fixture, &failed).await;
        quiet(&mut fixture).await;
        wait_for(|| {
            let screen = fixture.screen();
            screen.contains("Sled positioned on Trail")
                && screen.contains("Position effects degraded")
                && screen.contains("Creation could not be confirmed")
        })
        .await;
    });
}

#[test]
fn contextual_rejections_are_correlated_without_join_or_presentation() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(SPAN)).await;
        for command in ["hike Rejected", "hike trail Rejected"] {
            let request = invoke(&mut fixture, SPAN, command).await;
            let rejection = json!({
                "schema_version": 1, "request_id": request["request_id"],
                "command": "travel.hike", "status": "error",
                "error": {"code": "command_unavailable", "message": "Hike unavailable here."}
            });
            send_reply(&mut fixture, "SledServ", &rejection).await;
            wait_for(|| fixture.screen().contains("Hike unavailable here.")).await;
            quiet(&mut fixture).await;
            assert!(focused(&fixture, SPAN));
            assert!(fixture.ui.pending_sledserv_origins().is_empty());
        }
    });
}

#[test]
fn removed_commands_report_unknown_and_leave_the_conversation_open() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(TRAIL)).await;
        wait_for(|| {
            fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(TRAIL)))
        })
        .await;
        fixture
            .tui
            .focus_chan_tab(SERV, ChanNameRef::new(&channel(TRAIL)));
        for command in ["/close", "/reload", "/trail hike Test", "/span hike Test"] {
            type_command(&fixture, command).await;
            wait_for(|| {
                fixture.screen().contains(&format!(
                    "Unknown command: {}",
                    command.split_whitespace().next().unwrap()
                ))
            })
            .await;
            assert!(focused(&fixture, TRAIL));
            quiet(&mut fixture).await;
        }
    });
}

#[test]
fn closed_origin_uses_connection_feedback_and_late_join_preserves_membership() {
    run_with_timeout(Duration::from_secs(45), async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(OTHER)).await;
        fixture.join(&channel(TRAIL)).await;
        let request = invoke(&mut fixture, TRAIL, "hike Prepare notes").await;
        let origin = channel(TRAIL);
        let origin = ChanNameRef::new(&origin);
        fixture.client.part(origin, None);
        assert_eq!(fixture.until(|_| true).await, format!("PART #{TRAIL}"));
        fixture
            .send(&[format!(":{}!u@h PART #{TRAIL}", fixture.nick())])
            .await;
        wait_for(|| !fixture.ui.joins.is_joined(SERV, origin)).await;
        fixture.ui.close_chan_tab(SERV, origin);
        wait_for(|| {
            !fixture
                .tui
                .chan_tab_exists(SERV, ChanNameRef::new(&channel(TRAIL)))
        })
        .await;
        let reply = response(&request, "span", TRAIL, SPAN, "Prepare notes");
        send_reply(&mut fixture, "SledServ", &reply).await;
        expect_join(&mut fixture, SPAN).await;

        tokio::time::pause();
        tokio::time::advance(super::ACCESS_TIMEOUT + Duration::from_millis(1)).await;
        tokio::time::resume();
        fixture.tui.focus_server_tab(SERV);
        fixture.ui.draw();
        wait_for(|| fixture.screen().contains("confirmation timed out")).await;
        let focus = fixture.ui.current_tab();
        fixture.join(&channel(SPAN)).await;
        quiet(&mut fixture).await;
        assert_eq!(fixture.ui.current_tab(), focus);
        assert!(
            fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(SPAN)))
        );
        assert!(
            !fixture
                .tui
                .chan_tab_exists(SERV, ChanNameRef::new(&channel(TRAIL)))
        );
    });
}

#[test]
fn expired_and_disconnected_invocations_cannot_transfer_to_replacement_connection() {
    run_with_timeout(Duration::from_secs(45), async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(TRAIL)).await;
        let request = invoke(&mut fixture, TRAIL, "hike Prepare notes").await;
        let expired = response(&request, "span", TRAIL, SPAN, "Prepare notes");

        tokio::time::pause();
        tokio::time::advance(super::REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        tokio::time::resume();
        wait_for(|| {
            fixture
                .screen()
                .contains("Establishment could not be confirmed")
        })
        .await;
        send_reply(&mut fixture, "SledServ", &expired).await;
        quiet(&mut fixture).await;

        let request = invoke(&mut fixture, TRAIL, "hike Prepare notes").await;
        let disconnected = response(&request, "span", TRAIL, SPAN, "Prepare notes");
        crate::conn::handle_conn_ev(&fixture.ui, &fixture.client, Event::Disconnected);
        assert!(matches!(
            fixture
                .ui
                .consume_sledserv_reply(SERV, "SledServ", &disconnected.to_string()),
            Some(crate::ui::SledservReply::Displayed)
        ));

        let fresh_id = ulid::Ulid::new().to_string();
        assert!(fixture.ui.record_sledserv_request(
            fixture.ui.current_tab().unwrap(),
            "hike Prepare notes",
            &fresh_id
        ));
        let retired = response(
            &json!({"request_id":fresh_id}),
            "span",
            TRAIL,
            SPAN,
            "Prepare notes",
        );
        let _replacement = crate::sledserv::ConnectionLifetime::begin(&fixture.ui, SERV);
        assert!(matches!(
            fixture
                .ui
                .consume_sledserv_reply(SERV, "SledServ", &retired.to_string()),
            Some(crate::ui::SledservReply::Displayed)
        ));
        assert!(fixture.ui.pending_sledserv_origins().is_empty());
    });
}

#[test]
fn unable_to_queue_join_reports_unsent_and_disconnect_after_queue_reports_unconfirmed() {
    run(async {
        struct SendJoin(bool);
        impl crate::conn::Client for SendJoin {
            fn get_serv_name(&self) -> &str {
                SERV
            }
            fn get_nick(&self) -> String {
                "musher".to_owned()
            }
            fn is_nick_accepted(&self) -> bool {
                true
            }
            fn join(&self, _: &ChanNameRef) -> bool {
                self.0
            }
            fn send_sledserv_request(&self, _: &str, _: Option<&str>) {
                unreachable!()
            }
        }

        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(TRAIL)).await;
        wait_for(|| focused(&fixture, TRAIL)).await;
        for (queued, expected) in [
            (false, "JOIN could not be sent"),
            (true, "access could not be confirmed"),
        ] {
            assert!(fixture.ui.record_sledserv_request(
                fixture.ui.current_tab().unwrap(),
                "hike Prepare notes",
                REQUEST_ID
            ));
            let response = response(
                &json!({"request_id":REQUEST_ID}),
                "span",
                TRAIL,
                SPAN,
                "Prepare notes",
            );
            let reply = fixture
                .ui
                .consume_sledserv_reply(SERV, "SledServ", &response.to_string())
                .unwrap();
            let client = SendJoin(queued);
            crate::sledserv::apply_reply(&client, &fixture.ui, SERV, reply);
            if queued {
                crate::conn::handle_conn_ev(&fixture.ui, &client, Event::Disconnected);
            }
            fixture.ui.draw();
            wait_for(|| fixture.screen().contains(expected)).await;
        }
    });
}

#[test]
fn correlated_committed_receipts_supply_cues_once_independently_of_join_instruction() {
    use crate::sledserv::PendingRequests;
    let origin = MsgSource::Serv { serv: SERV.into() };
    for (kind, parent, entity, degraded) in [
        ("trail", EXPEDITION, TRAIL, false),
        ("span", TRAIL, SPAN, true),
    ] {
        let pending = PendingRequests::default();
        let command = "/hike Name";
        let request = json!({"request_id": REQUEST_ID});
        assert!(pending.record_hike(origin.clone(), command, REQUEST_ID, None));
        let mut packet = response(&request, kind, parent, entity, "Name");
        // The managed cue depends on creation, even if the access instruction
        // is unusable by an unmanaged client.
        packet["data"]["membership"] = json!({"operation":"join","channel_ulid":OTHER});
        if kind == "trail" {
            packet["data"]["entity"]["established_current"] = json!(true);
        }
        if degraded {
            packet["data"]["position"] = json!({"expedition_id":EXPEDITION,"trail_id":TRAIL,
                "effects":{"status":"degraded","stage":"paths","detail":"unavailable"}});
        }
        let reply = pending
            .consume(SERV, "SledServ", &packet.to_string())
            .unwrap()
            .hike
            .unwrap();
        assert!(reply.join.is_none());
        let cue = serde_json::to_value(reply.cue.unwrap()).unwrap();
        assert_eq!(cue["request_id"], REQUEST_ID);
        assert_eq!(cue["command"], format!("travel.{kind}.hike"));
        assert_eq!(cue["entity_id"], entity);
        assert_eq!(cue["parent_id"], parent);
        assert_eq!(
            cue["established_current"],
            if kind == "trail" {
                json!(true)
            } else {
                Value::Null
            }
        );
        assert_eq!(
            cue["outcome"],
            if degraded {
                "committed_degraded"
            } else {
                "committed"
            }
        );
        assert!(
            pending
                .consume(SERV, "SledServ", &packet.to_string())
                .is_none()
        );
    }
    for (field, invalid) in [
        ("ulid", json!("invalid")),
        ("parent_id", json!(SPAN)),
        ("kind", json!("trail")),
    ] {
        let pending = PendingRequests::default();
        assert!(pending.record_hike(origin.clone(), "/hike Name", REQUEST_ID, None));
        let mut packet = response(
            &json!({"request_id":REQUEST_ID}),
            "span",
            TRAIL,
            SPAN,
            "Name",
        );
        packet["data"]["entity"][field] = invalid;
        let reply = pending
            .consume(SERV, "SledServ", &packet.to_string())
            .unwrap()
            .hike
            .unwrap();
        assert!(reply.cue.is_none() && reply.join.is_none());
    }
    for code in [
        "creation_unconfirmed",
        "position_unconfirmed",
        "creation_rejected",
    ] {
        let pending = PendingRequests::default();
        assert!(pending.record_hike(origin.clone(), "/hike Name", REQUEST_ID, None));
        let packet = json!({"schema_version":1,"request_id":REQUEST_ID,"command":"travel.span.hike",
            "status":"error","error":{"code":code,"message":"not established",
            "position":{"expedition_id":EXPEDITION,"trail_id":TRAIL}}});
        let reply = pending
            .consume(SERV, "SledServ", &packet.to_string())
            .unwrap()
            .hike
            .unwrap();
        assert!(reply.cue.is_none() && reply.join.is_none());
    }
}

#[path = "sledserv_expedition_hike_tests.rs"]
mod expedition;

#[path = "sledserv_whoa_journey.rs"]
mod whoa;
