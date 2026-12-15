use super::*;
use libtiny_common::ChanName;

fn channel(serv: &str, chan: &str) -> MsgSource {
    MsgSource::Chan {
        serv: serv.to_owned(),
        chan: ChanName::new(chan.to_owned()),
    }
}

fn ok_response(command: &str, data: &str) -> Response {
    serde_json::from_str(&format!(
            r#"{{"schema_version":1,"request_id":"01J00000000000000000000000","command":"{command}","status":"ok","data":{data}}}"#
        ))
        .unwrap()
}

#[test]
fn matches_out_of_order_responses_by_command() {
    let pending = PendingRequests::default();
    pending.record(
        channel("irc", "#first"),
        "hint",
        "01J00000000000000000000000",
    );
    pending.record(
        channel("irc", "#second"),
        "ets",
        "01J00000000000000000000001",
    );

    let response = pending
            .consume(
                "irc",
                "sledserv",
                r#"{"schema_version":1,"request_id":"01J00000000000000000000001","command":"travel.ets","status":"ok","data":{"expedition":{"ulid":"E1","name":"Moonshot"},"trail":{"ulid":"T1","name":"North"},"spans":[]}}"#,
            )
            .unwrap();

    assert_eq!(response.origin, channel("irc", "#second"));
    assert!(response.lines.is_empty());
    assert!(!response.is_feedback);
    assert_eq!(pending.origins(), [channel("irc", "#first")]);
}

#[test]
fn shutdown_acknowledgement_uses_runtime_command_and_local_message() {
    let pending = PendingRequests::default();
    let origin = channel("irc", "#01J00000000000000000000000");
    pending.record(origin.clone(), "shutdown", "01J00000000000000000000000");

    let response = pending
            .consume(
                "irc",
                NICK,
                r#"{"schema_version":1,"request_id":"01J00000000000000000000000","command":"runtime.shutdown","status":"ok","data":{"message":"Sledteam shutdown request sent."}}"#,
            )
            .unwrap();

    assert_eq!(response.origin, origin);
    assert_eq!(response.lines, ["Shutting down Sledteam…"]);
    assert!(pending.origins().is_empty());
}

#[test]
fn shutdown_error_shows_only_the_user_facing_message() {
    let pending = PendingRequests::default();
    pending.record(
        channel("irc", "#01J00000000000000000000000"),
        "shutdown",
        "01J00000000000000000000000",
    );

    let response = pending
            .consume(
                "irc",
                NICK,
                r#"{"schema_version":1,"request_id":"01J00000000000000000000000","command":"runtime.shutdown","status":"error","error":{"code":"shutdown_request_failed","message":"Could not contact the runtime."}}"#,
            )
            .unwrap();

    assert_eq!(response.lines, ["Could not contact the runtime."]);
    assert!(response.is_feedback);
    assert!(pending.origins().is_empty());
}

#[test]
fn syntax_errors_render_usage_without_protocol_details() {
    let cases = [(
        "shutdown foo",
        "runtime.shutdown",
        r#"["shutdown"]"#,
        vec!["Usage: /shutdown"],
    )];

    for (request, command, usage, expected) in cases {
        let pending = PendingRequests::default();
        pending.record(
            channel("irc", "#commands"),
            request,
            "01J00000000000000000000000",
        );
        let packet = format!(
            r#"{{"schema_version":1,"request_id":"01J00000000000000000000000","command":"{command}","status":"error","error":{{"code":"invalid_command_syntax","message":"Invalid command syntax.","usage":{usage}}}}}"#
        );
        let response = pending.consume("irc", NICK, &packet).unwrap();
        assert_eq!(response.lines, expected, "{request}");
        assert!(response.is_feedback, "{request}");
        assert!(response.lines.iter().all(|line| {
            !line.contains("SledServ")
                && !line.contains("invalid_command_syntax")
                && !line.contains("travel.")
                && !line.contains("runtime.")
        }));
    }
}

#[test]
fn unknown_and_domain_errors_keep_their_readable_messages() {
    for (request, command, code, message) in [
        (
            "bearings",
            "sledserv.command",
            "unknown_command",
            "Unknown command: /bearings",
        ),
        (
            "hint",
            "travel.hint",
            "origin_required",
            "A hint requires a Terrain channel origin.",
        ),
    ] {
        let pending = PendingRequests::default();
        pending.record(
            channel("irc", "#commands"),
            request,
            "01J00000000000000000000000",
        );
        let packet = format!(
            r#"{{"schema_version":1,"request_id":"01J00000000000000000000000","command":"{command}","status":"error","error":{{"code":"{code}","message":"{}"}}}}"#,
            message.replace('"', "\\\"")
        );
        let response = pending.consume("irc", NICK, &packet).unwrap();
        assert_eq!(response.lines, [message]);
        assert!(response.is_feedback, "{request}");
    }
}

#[test]
fn leaves_unrecognized_messages_and_senders_alone() {
    let pending = PendingRequests::default();
    let origin = channel("irc", "#01J00000000000000000000000");
    pending.record(origin.clone(), "ets", "01J00000000000000000000000");

    assert!(pending.consume("irc", "alice", "hello").is_none());
    assert!(pending.consume("irc", NICK, "not json").is_none());
    assert!(
            pending
                .consume(
                    "irc",
                    NICK,
                    r#"{"schema_version":1,"request_id":"01J00000000000000000000000","command":"travel.hint","status":"ok"}"#,
                )
                .is_none()
        );
    assert_eq!(pending.origins(), [origin]);
}

#[test]
fn unsupported_success_response_keeps_structured_fallback() {
    assert_eq!(
        format_response(ok_response("future.command", r#"{"name":"Moonshot"}"#)),
        ["Sledteam future.command:", "name: Moonshot"]
    );
}

#[test]
fn channel_resolution_continuation_returns_only_a_canonical_ulid() {
    let pending = PendingRequests::default();
    pending.record_join(
        channel("irc", "#current"),
        "channel resolve wheel",
        "01J00000000000000000000000",
    );
    let response = pending.consume("irc", NICK, r#"{"schema_version":1,"request_id":"01J00000000000000000000000","command":"channel.resolve","status":"ok","data":{"ulid":"01J00000000000000000000000","label":"wheel"}}"#).unwrap();
    assert_eq!(
        response.join_ulid.as_deref(),
        Some("01J00000000000000000000000")
    );
    assert_eq!(response.join_label.as_deref(), Some("wheel"));

    pending.record_join(
        channel("irc", "#current"),
        "channel resolve wheel",
        "01J00000000000000000000000",
    );
    let response = pending.consume("irc", NICK, r#"{"schema_version":1,"request_id":"01J00000000000000000000000","command":"channel.resolve","status":"ok","data":{"ulid":"not-a-ulid","label":"wheel"}}"#).unwrap();
    assert!(response.join_ulid.is_none());
    assert!(response.join_label.is_none());
    assert!(response.is_feedback);
}

#[test]
fn channel_resolution_failures_never_resume_a_join() {
    for code in [
        "channel_not_found",
        "channel_ambiguous",
        "channel_resolution_failed",
    ] {
        let pending = PendingRequests::default();
        pending.record_join(
            channel("irc", "#current"),
            "channel resolve Some label",
            "01J00000000000000000000000",
        );
        let packet = format!(
            r#"{{"schema_version":1,"request_id":"01J00000000000000000000000","command":"channel.resolve","status":"error","error":{{"code":"{code}","message":"resolution failed"}}}}"#
        );
        let response = pending.consume("irc", NICK, &packet).unwrap();
        assert!(response.join_ulid.is_none());
        assert!(response.is_feedback);
        assert_eq!(response.lines, ["resolution failed"]);
    }
}
