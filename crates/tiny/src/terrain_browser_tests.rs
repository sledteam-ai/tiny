use std::cell::RefCell;

use libtiny_client::Event;
use libtiny_tui::{TUI, test_utils::buffer_str};
use serde_json::{Value, json};
use term_input::{Arrow, Key};

use crate::test_input::TestInput;

use super::*;

const SERVER: &str = "Vocal";
const EXPEDITION_A: &str = "00000000000000000000000001";
const EXPEDITION_B: &str = "00000000000000000000000002";

#[derive(Default)]
struct WireClient(RefCell<Vec<Value>>);

impl Client for WireClient {
    fn get_serv_name(&self) -> &str {
        SERVER
    }
    fn get_nick(&self) -> String {
        "musher".into()
    }
    fn is_nick_accepted(&self) -> bool {
        true
    }
    fn join(&self, _: &libtiny_common::ChanNameRef) -> bool {
        panic!("browser must never JOIN a channel")
    }
    fn send_sledserv_request(&self, request: &str, _origin: Option<&str>) {
        self.0
            .borrow_mut()
            .push(serde_json::from_str(request).unwrap());
    }
}

fn reply(ui: &UI, client: &WireClient, id: &Value, command: &str, outcome: Value) {
    let mut envelope = json!({"schema_version":1,"request_id":id,"command":command});
    envelope
        .as_object_mut()
        .unwrap()
        .extend(outcome.as_object().unwrap().clone());
    receive(
        ui,
        client,
        &format!(":SledServ!sled@localhost PRIVMSG musher :{envelope}"),
    );
}

fn receive(ui: &UI, client: &WireClient, line: &str) {
    let message = libtiny_wire::parse_irc_msg(&mut format!("{line}\r\n").into_bytes())
        .unwrap()
        .unwrap();
    crate::conn::handle_conn_ev(ui, client, Event::Msg(message));
    ui.draw();
}

fn screen(tui: &TUI) -> String {
    buffer_str(&tui.get_front_buffer(), 60, 12)
}

fn origin() -> MsgSource {
    MsgSource::Serv {
        serv: SERVER.into(),
    }
}

fn take_request(client: &WireClient, command: &str) -> Value {
    let request = client.0.borrow_mut().remove(0);
    assert_eq!(request["command"], command);
    assert_eq!(request["origin"], Value::Null);
    request["request_id"].clone()
}

fn send_expansion(ui: &UI, client: &WireClient, event: libtiny_common::Event) -> Value {
    let libtiny_common::Event::Terrain {
        invocation,
        action: TerrainAction::Expand { expedition },
    } = event
    else {
        panic!("expected Terrain expansion, got {event:?}")
    };
    assert_eq!(
        ui.ui.terrain_browser_server(&invocation).as_deref(),
        Some(SERVER)
    );
    let expected_command = format!("expedition subtree {expedition}");
    send(
        ui,
        Some(client),
        origin(),
        ulid::Ulid::new().to_string(),
        BrowserRequest {
            invocation,
            expedition: Some(expedition),
        },
    );
    take_request(client, &expected_command)
}

#[tokio::test]
async fn browser_routes_out_of_order_replies_and_discards_late_or_disconnected_replies() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (input, stream) = TestInput::new();
            let (tui, mut events) = TUI::run_test(60, 12, stream);
            let ui = UI::new(tui.clone(), None, Default::default());
            ui.new_server_tab(SERVER, None);
            let target = libtiny_common::MsgTarget::Server { serv: SERVER };
            ui.add_client_msg("Conversation marker", &target);
            ui.draw();
            let original = screen(&tui);
            let client = WireClient::default();

            open(&ui, Some(&client), origin());
            let dismissed = take_request(&client, "terrain browse");
            assert!(screen(&tui).contains("Loading Terrain"));
            input.press(Key::Esc).await;
            assert_eq!(screen(&tui), original);

            open(&ui, Some(&client), origin());
            let current = take_request(&client, "terrain browse");
            receive(&ui, &client, ":irc 401 musher SledServ :No such nick");
            assert!(screen(&tui).contains("Loading Terrain"));
            reply(
                &ui,
                &client,
                &dismissed,
                INVENTORY_COMMAND,
                json!({"status":"error",
            "error":{"code":"terrain_read_failed","message":"Stale inventory"}}),
            );
            assert!(screen(&tui).contains("Loading Terrain"));
            assert!(!screen(&tui).contains("Stale inventory"));
            reply(
                &ui,
                &client,
                &current,
                INVENTORY_COMMAND,
                json!({"status":"ok","data":{
                    "roots":[{"ulid":EXPEDITION_B,"name":"Second","children":null},
                        {"ulid":EXPEDITION_A,"name":"First","children":null}],"occupied":[]
                }}),
            );
            input.press(Key::Arrow(Arrow::Right)).await;
            let first = send_expansion(&ui, &client, events.try_recv().unwrap());
            input.press(Key::Arrow(Arrow::Right)).await;
            assert!(events.try_recv().is_err());
            input.press(Key::Arrow(Arrow::Down)).await;
            input.press(Key::Arrow(Arrow::Right)).await;
            let second = send_expansion(&ui, &client, events.try_recv().unwrap());
            reply(
                &ui,
                &client,
                &second,
                SUBTREE_COMMAND,
                json!({"status":"ok","data":{
                    "expedition_id":EXPEDITION_B,"trails":[
                        {"ulid":"00000000000000000000000003","name":"Second child","children":[]}]
                }}),
            );
            reply(
                &ui,
                &client,
                &first,
                SUBTREE_COMMAND,
                json!({"status":"error",
            "error":{"code":"response_too_large","message":"First branch too large"}}),
            );
            let shown = screen(&tui);
            assert!(shown.contains("Second child") && shown.contains("First branch too large"));

            input.press(Key::Arrow(Arrow::Up)).await;
            input.press(Key::Arrow(Arrow::Right)).await;
            let retry = send_expansion(&ui, &client, events.try_recv().unwrap());
            ui.clear_sledserv_requests(SERVER);
            assert!(screen(&tui).contains("Vocal is disconnected"));
            reply(
                &ui,
                &client,
                &retry,
                SUBTREE_COMMAND,
                json!({"status":"ok","data":{
                    "expedition_id":EXPEDITION_A,"trails":[
                        {"ulid":"00000000000000000000000004","name":"Stale child","children":[]}]
                }}),
            );
            assert!(!screen(&tui).contains("Stale child"));
            input.press(Key::Esc).await;
            assert_eq!(screen(&tui), original);

            open(&ui, Some(&client), origin());
            let empty = take_request(&client, "terrain browse");
            reply(
                &ui,
                &client,
                &empty,
                INVENTORY_COMMAND,
                json!({"status":"ok","data":{"roots":[],"occupied":[]}}),
            );
            assert!(screen(&tui).contains("No Terrain to browse"));
            input.press(Key::Esc).await;
            assert_eq!(screen(&tui), original);

            open(&ui, Some(&client), origin());
            let failed = take_request(&client, "terrain browse");
            reply(
                &ui,
                &client,
                &failed,
                INVENTORY_COMMAND,
                json!({"status":"error",
            "error":{"code":"terrain_read_failed","message":"Unable to retrieve Terrain."}}),
            );
            assert!(screen(&tui).contains("Unable to retrieve Terrain."));
            input.press(Key::Esc).await;
            assert_eq!(screen(&tui), original);

            open(&ui, None, origin());
            assert!(screen(&tui).contains("Vocal is disconnected"));
            input.press(Key::Esc).await;
            reply(
                &ui,
                &client,
                &empty,
                INVENTORY_COMMAND,
                json!({"status":"ok","data":null}),
            );
            assert_eq!(screen(&tui), original);
            assert!(!ui.user_tab_exists(SERVER, "SledServ"));
            assert!(client.0.borrow().is_empty());
            assert!(events.try_recv().is_err());
        })
        .await;
}

#[tokio::test]
async fn uncorrelated_browser_shaped_replies_reach_the_query_tab() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let valid = json!({
                "schema_version": 1,
                "command": INVENTORY_COMMAND,
                "request_id": EXPEDITION_A,
                "status": "ok",
            });
            let variant = |field: &str, value: Value| {
                let mut message = valid.clone();
                message[field] = value;
                message
            };
            let replies = [
                json!({"command": INVENTORY_COMMAND}),
                json!({"schema_version": 1, "command": SUBTREE_COMMAND, "status": "ok"}),
                variant("request_id", json!("invalid")),
                variant("request_id", Value::Null),
                variant("schema_version", json!(2)),
                variant("status", json!("unknown")),
                variant("status", json!("error")),
            ];
            for message in replies {
                let (tui, _events) = TUI::run_test(60, 12, tokio_stream::pending());
                let ui = UI::new(tui, None, Default::default());
                ui.new_server_tab(SERVER, None);
                receive(
                    &ui,
                    &WireClient::default(),
                    &format!(":SledServ!sled@localhost PRIVMSG musher :{message}"),
                );
                assert!(ui.user_tab_exists(SERVER, "SledServ"), "{message}");
            }
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn unanswered_browser_request_times_out_and_discards_late_reply() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (input, stream) = TestInput::new();
            let (tui, _events) = TUI::run_test(60, 12, stream);
            let ui = UI::new(tui.clone(), None, Default::default());
            ui.new_server_tab(SERVER, None);
            let client = WireClient::default();

            open(&ui, Some(&client), origin());
            let id = take_request(&client, "terrain browse");
            receive(&ui, &client, ":irc 401 musher SledServ :No such nick");

            let margin = Duration::from_millis(100);
            // Paused time advances when tasks are idle, including the timer task.
            tokio::time::sleep(REQUEST_TIMEOUT - margin).await;
            assert!(screen(&tui).contains("Loading Terrain"));
            tokio::time::sleep(margin * 2).await;
            assert!(screen(&tui).contains("Terrain request timed out."));

            reply(
                &ui,
                &client,
                &id,
                INVENTORY_COMMAND,
                json!({"status":"ok","data":{"roots":[],"occupied":[]}}),
            );
            assert!(screen(&tui).contains("Terrain request timed out."));
            input.press(Key::Esc).await;
            assert!(!ui.user_tab_exists(SERVER, "SledServ"));
        })
        .await;
}
