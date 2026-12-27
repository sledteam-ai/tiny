use super::*;

#[test]
fn conclusion_removes_only_the_span_regardless_of_receipt_order() {
    use crate::control::tests::SocketFixture;
    run(async {
        for receipt in ["before", "after", "missing"] {
            let mut fixture = Fixture::connect("").await;
            let socket = SocketFixture::new();
            let endpoint = socket.start(&fixture);
            fixture
                .send(&[format!(":test 376 {} :End of MOTD", fixture.nick())])
                .await;
            wait_for(|| fixture.ui.joins.ready(&fixture.client)).await;
            for id in [TRAIL, OTHER, SPAN] {
                fixture
                    .ui
                    .set_sledteam_channel_label(SERV, id, id.to_owned());
                fixture.join(&channel(id)).await;
                wait_for(|| focused(&fixture, id)).await;
            }
            let request = invoke(&mut fixture, SPAN, "whoa").await;
            let response = json!({"schema_version":1,"command":"travel.span.whoa",
                "request_id":request["request_id"],"status":"ok","data":{"span_id":SPAN,"outcome":"accepted"}});
            if receipt == "before" {
                send_reply(&mut fixture, "SledServ", &response).await;
                wait_for(|| fixture.screen().contains("Span conclusion accepted.")).await;
                fixture
                    .ui
                    .focus_chan_tab(SERV, ChanNameRef::new(&channel(TRAIL)));
            }
            let absence = json!({"kind":"inspect_absence","channel":channel(SPAN)});
            assert_eq!(
                socket.call(absence.clone()).await.unwrap()["status"],
                "busy"
            );
            fixture
                .send(&[format!(
                    ":{}!sled@localhost PART #{SPAN} :Span conclusion",
                    fixture.nick()
                )])
                .await;
            let name = channel(SPAN);
            let target = ChanNameRef::new(&name);
            wait_for(|| !fixture.ui.joins.is_joined(SERV, target)).await;
            assert!(!fixture.ui.chan_tab_exists(SERV, target));
            let reply = socket.call(absence).await.unwrap();
            assert_eq!(reply["status"], "ok");
            let membership = &reply["membership"];
            assert_eq!(membership["connection"], "connected");
            for field in ["confirmed_channels", "confirmed_terrain"] {
                assert_eq!(membership[field], json!([channel(TRAIL), channel(OTHER)]));
            }
            for field in ["pending_joins", "pending_parts"] {
                assert_eq!(membership[field], json!([]));
            }
            for id in [TRAIL, OTHER] {
                assert!(
                    fixture
                        .ui
                        .chan_tab_exists(SERV, ChanNameRef::new(&channel(id)))
                );
            }
            if receipt == "before" {
                assert!(focused(&fixture, TRAIL));
            }
            let focus = fixture.ui.current_tab();
            assert!(focused(&fixture, TRAIL) || focused(&fixture, OTHER));
            if receipt == "after" {
                send_reply(&mut fixture, "SledServ", &response).await;
                send_reply(&mut fixture, "SledServ", &response).await;
            }
            quiet(&mut fixture).await;
            assert_eq!(fixture.ui.current_tab(), focus);
            assert!(!fixture.ui.chan_tab_exists(SERV, target));
            fixture.tui.focus_server_tab(SERV);
            fixture.ui.draw();
            assert_eq!(
                fixture
                    .screen()
                    .matches("Span conclusion accepted.")
                    .count(),
                usize::from(receipt == "after")
            );
            assert!(!fixture.screen().contains("travel.span.whoa"));
            endpoint.abort();
        }
    });
}

#[test]
fn retirement_needs_neither_a_local_command_nor_a_receipt() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        let name = channel(SPAN);
        let target = ChanNameRef::new(&name);
        fixture
            .ui
            .set_sledteam_channel_label(SERV, SPAN, "Task".into());
        fixture.join(&name).await;
        wait_for(|| focused(&fixture, SPAN)).await;
        fixture
            .send(&[
                format!(":peer!u@h PART {name} :Span conclusion"),
                format!(":peer!u@h PRIVMSG {name} :Span conclusion"),
            ])
            .await;
        quiet(&mut fixture).await;
        assert!(fixture.ui.joins.is_joined(SERV, target));
        assert!(fixture.ui.chan_tab_exists(SERV, target));
        fixture
            .send(&[format!(
                ":{}!sled@localhost PART {name} :Span conclusion",
                fixture.nick()
            )])
            .await;
        wait_for(|| !fixture.ui.chan_tab_exists(SERV, target)).await;
        quiet(&mut fixture).await;
        assert!(!fixture.ui.joins.is_joined(SERV, target));
    });
}

#[test]
fn whoa_replies_before_departure_and_missing_receipts_never_continue_locally() {
    run_with_timeout(Duration::from_secs(45), async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(SPAN)).await;
        let request = invoke(&mut fixture, SPAN, "whoa").await;
        let response = json!({"schema_version":1,"command":"travel.span.whoa",
            "request_id":request["request_id"],"status":"error","error":{"code":"conclusion_rejected","message":"Span conclusion rejected."}});
        send_reply(&mut fixture, "SledServ", &response).await;
        wait_for(|| fixture.screen().contains("Span conclusion rejected.")).await;
        let request = invoke(&mut fixture, SPAN, "whoa").await;
        tokio::time::pause();
        tokio::time::advance(super::super::REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        tokio::time::resume();
        wait_for(|| fixture.screen().contains("Span conclusion unconfirmed")).await;
        let late = json!({"schema_version":1,"command":"travel.span.whoa",
            "request_id":request["request_id"],"status":"ok","data":{"span_id":SPAN,"outcome":"completed"}});
        send_reply(&mut fixture, "SledServ", &late).await;
        quiet(&mut fixture).await;
        assert!(focused(&fixture, SPAN));
        assert!(
            fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(SPAN)))
        );
        assert!(!fixture.screen().contains("Span conclusion complete."));
    });
}
