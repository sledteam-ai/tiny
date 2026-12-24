use super::*;

#[test]
fn whoa_acceptance_survives_server_part_without_a_client_action() {
    run(async {
        let mut fixture = Fixture::connect("").await;
        fixture.join(&channel(OTHER)).await;
        fixture.join(&channel(SPAN)).await;
        let request = invoke(&mut fixture, SPAN, "whoa").await;
        let response = json!({"schema_version":1,"command":"travel.span.whoa",
          "request_id":request["request_id"],"status":"ok","data":{"span_id":SPAN,"outcome":"accepted"}});
        let name = channel(SPAN);
        let source = ChanNameRef::new(&name);
        fixture
            .send(&[format!(
                ":{}!u@h PART #{SPAN} :Span conclusion",
                fixture.nick()
            )])
            .await;
        wait_for(|| !fixture.ui.joins.is_joined(SERV, source)).await;
        let focus = fixture.ui.current_tab();
        send_reply(&mut fixture, "SledServ", &response).await;
        send_reply(&mut fixture, "SledServ", &response).await;
        quiet(&mut fixture).await;
        assert_eq!(fixture.ui.current_tab(), focus);
        assert!(
            fixture
                .ui
                .joins
                .is_joined(SERV, ChanNameRef::new(&channel(OTHER)))
        );
        assert_eq!(
            fixture
                .screen()
                .matches("Span conclusion accepted.")
                .count(),
            1
        );
        assert!(!fixture.screen().contains("travel.span.whoa"));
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
