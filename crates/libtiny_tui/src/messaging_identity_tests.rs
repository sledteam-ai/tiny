use super::*;

#[test]
fn message_ids_remain_on_buffered_utterances_and_stay_out_of_line_text() {
    let mut widget = MessagingUI::new(80, 10, 10, Layout::Compact);
    let ts = Timestamp { hour: 12, min: 30 };
    widget.add_privmsg("alice", "Alice", "same", ts, false, false, Some("one"));
    widget.add_privmsg("alice", "Alice", "same", ts, false, false, Some("two"));
    widget.add_multiline_privmsg(
        "alice",
        "Alice",
        &["first".into(), "".into(), "  last  ".into()],
        ts,
        false,
        Some("three"),
    );
    widget.add_privmsg("bob", "Bob", "ordinary", ts, false, false, None);

    assert_eq!(
        widget.msg_area.message_ids(),
        [
            Some("one"),
            Some("two"),
            Some("three"),
            Some("three"),
            Some("three"),
            Some("three"),
            None
        ]
    );
    assert_eq!(
        widget.lines_text(),
        [
            "12:30 Alice: same",
            "Alice: same",
            "Alice:",
            "first",
            "",
            "  last  ",
            "Bob: ordinary"
        ]
    );
}
