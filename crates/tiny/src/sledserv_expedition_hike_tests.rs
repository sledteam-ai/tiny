use super::*;

#[test]
fn root_hike_receipt_is_correlated_and_requires_no_parent_or_position() {
    use crate::sledserv::PendingRequests;
    for invalid in [
        None,
        Some("parent_id"),
        Some("established_current"),
        Some("position"),
    ] {
        let pending = PendingRequests::default();
        assert!(pending.record_hike(
            MsgSource::Serv { serv: SERV.into() },
            "/hike expedition North",
            REQUEST_ID,
            None
        ));
        let mut packet = response(
            &json!({"request_id":REQUEST_ID}),
            "expedition",
            TRAIL,
            EXPEDITION,
            "North",
        );
        packet["data"]["entity"]
            .as_object_mut()
            .unwrap()
            .remove("parent_id");
        packet["data"]["entity"]["effects"] =
            json!({"status":"degraded","stage":"paths","detail":"unavailable"});
        match invalid {
            Some("parent_id") => packet["data"]["entity"]["parent_id"] = json!(TRAIL),
            Some("established_current") => {
                packet["data"]["entity"]["established_current"] = json!(false)
            }
            Some("position") => {
                packet["data"]["position"] = json!({"expedition_id":EXPEDITION,"trail_id":TRAIL})
            }
            _ => {}
        }
        let reply = pending
            .consume(SERV, "SledServ", &packet.to_string())
            .unwrap()
            .hike
            .unwrap();
        if invalid.is_none() {
            assert!(reply.join.is_some());
            let cue = serde_json::to_value(reply.cue.unwrap()).unwrap();
            assert!(cue.get("parent_id").is_none());
            assert_eq!(cue["outcome"], "committed_degraded");
            assert_eq!(cue["command"], "travel.expedition.hike");
            assert_eq!(cue["entity_id"], EXPEDITION);
        } else {
            assert!(reply.join.is_none() && reply.cue.is_none());
        }
        assert!(
            pending
                .consume(SERV, "SledServ", &packet.to_string())
                .is_none()
        );
    }
}

#[test]
fn unmanaged_expedition_hike_joins_on_invoking_connection() {
    run(async {
        let mut invoking = Fixture::connect("").await;
        invoking.join(&channel(EXPEDITION)).await;
        let request = invoke(&mut invoking, EXPEDITION, "hike expedition North").await;
        let mut reply = response(&request, "expedition", EXPEDITION, OTHER, "North");
        reply["data"]["entity"]
            .as_object_mut()
            .unwrap()
            .remove("parent_id");
        send_reply(&mut invoking, "SledServ", &reply).await;
        expect_join(&mut invoking, OTHER).await;
        assert!(focused(&invoking, EXPEDITION));
        invoking.join(&channel(OTHER)).await;
        wait_for(|| focused(&invoking, OTHER)).await;
        assert!(
            invoking
                .tui
                .chan_tab_exists(SERV, ChanNameRef::new(&channel(EXPEDITION)))
        );
        quiet(&mut invoking).await;
    });
}
