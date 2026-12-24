//! Whoa has a display-only receipt, independent of membership and focus.
use super::*;

pub(crate) const UNCONFIRMED_CONCLUSION: &str =
    "Span conclusion unconfirmed. Check /ets before trying again.";

pub(super) fn feedback(origin: &MsgSource, data: Option<&Value>) -> &'static str {
    let (MsgSource::Chan { chan, .. }, Some(data)) = (origin, data) else {
        return UNCONFIRMED_CONCLUSION;
    };
    let Some(span) = data["span_id"].as_str() else {
        return UNCONFIRMED_CONCLUSION;
    };
    if !crate::sledteam_session::is_canonical_ulid(span)
        || chan.display().strip_prefix('#') != Some(span)
    {
        return UNCONFIRMED_CONCLUSION;
    }
    match data["outcome"].as_str() {
        Some("accepted") => "Span conclusion accepted.",
        Some("committed_pending") => "Span concluded. Follow-up work is pending.",
        Some("committed_degraded") => "Span concluded. Some follow-up work needs attention.",
        Some("completed") => "Span conclusion complete.",
        _ => UNCONFIRMED_CONCLUSION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "01J00000000000000000000000";
    const B: &str = "01J00000000000000000000001";

    #[test]
    fn exact_response_only_once_per_connection_and_target() {
        let pending = PendingRequests::default();
        let source = MsgSource::Chan {
            serv: "serv".into(),
            chan: libtiny_common::ChanName::new(format!("#{B}")),
        };
        let receipt = |id: &str, cmd: &str, span: &str, status: &str| {
            serde_json::json!({
              "schema_version":1,"request_id":id,"command":cmd,"status":"ok",
              "data":{"span_id":span,"outcome":status}
            })
            .to_string()
        };
        let command = "travel.span.whoa";
        let accepted = receipt(A, command, B, "accepted");
        for (outcome, message) in [
            ("accepted", "accepted"),
            ("committed_pending", "pending"),
            ("committed_degraded", "attention"),
            ("completed", "complete"),
        ] {
            assert!(pending.record(source.clone(), "whoa", A));
            for (server, nick, body) in [
                ("other", "SledServ", accepted.clone()),
                ("serv", "actor", accepted.clone()),
                ("serv", "SledServ", receipt(B, command, B, outcome)),
                (
                    "serv",
                    "SledServ",
                    receipt(A, "travel.span.whoa.extra", B, outcome),
                ),
            ] {
                assert!(pending.consume(server, nick, &body).is_none());
            }
            let packet = receipt(A, command, B, outcome);
            let reply = pending.consume("serv", "SledServ", &packet).unwrap();
            assert!(reply.lines[0].contains(message));
            assert!(!reply.lines[0].contains(A));
            assert!(reply.hike.is_none() && reply.join_ulid.is_none());
            assert!(pending.consume("serv", "SledServ", &packet).is_none());
        }
        for body in [
            receipt(A, command, A, "accepted"),
            receipt(A, command, B, "unknown"),
        ] {
            assert!(pending.record(source.clone(), "whoa", A));
            let reply = pending.consume("serv", "SledServ", &body).unwrap();
            assert_eq!(reply.lines, [UNCONFIRMED_CONCLUSION]);
        }
        assert!(pending.record(source.clone(), "whoa", A));
        assert_eq!(pending.expire_mutation(A).unwrap().origin, source);
        assert!(pending.consume("serv", "SledServ", &accepted).is_none());
        assert!(pending.record(source.clone(), "whoa", B));
        assert_eq!(pending.clear_server("serv", true).len(), 1);
        assert!(
            pending
                .consume("serv", "SledServ", &receipt(B, command, B, "accepted"))
                .is_none()
        );
    }
}
