use super::*;

#[test]
fn message_ids_remain_on_buffered_utterances_and_stay_out_of_line_text() {
    let mut widget = MessagingUI::new(80, 10, 10, Layout::Compact);
    let ts = time::strptime("12:30", "%H:%M").unwrap();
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

#[test]
fn playback_keeps_membership_completion_and_full_scroll_buffers_intact() {
    let mut widget = MessagingUI::new(80, 10, 2, Layout::Compact);
    let ts = time::strptime("2024-01-01T12:30:00Z", "%Y-%m-%dT%H:%M:%SZ").unwrap();
    widget.add_privmsg("alice", "Alice", "live", ts, false, false, Some("one"));
    widget.join("bob", "Bob", Some(ts.into()), false);
    widget.insert_history(vec![crate::HistoryEntry {
        id: "one".into(),
        sender: "old".into(),
        recorded_name: None,
        body: "longer\nthan the buffer".into(),
        timestamp: ts,
    }]);
    assert_eq!(widget.nicks.to_strings(""), ["alice", "bob"]);
    assert!(widget.has_message("one"));
    assert!(widget.lines_text()[0].contains("Alice: live"));
    widget.join("carol", "Carol", Some(ts.into()), false);
    assert!(widget.lines_text()[1].contains("+Bob +Carol"));
    widget.add_client_msg("another row");
    assert!(!widget.has_message("one"));
}

#[test]
fn playback_splice_preserves_the_wrapped_viewport_during_retrieval() {
    let early = time::strptime("2024-01-01T12:30:00Z", "%Y-%m-%dT%H:%M:%SZ").unwrap();
    let late = time::strptime("2024-01-01T12:32:00Z", "%Y-%m-%dT%H:%M:%SZ").unwrap();
    let middle = time::strptime("2024-01-01T12:31:00Z", "%Y-%m-%dT%H:%M:%SZ").unwrap();
    let mut widget = MessagingUI::new(24, 6, 32, Layout::Compact);
    for n in 0..8 {
        widget.add_client_msg(&format!("early-{n}"));
    }
    widget.add_privmsg(
        "a",
        "a",
        "old view with several rows of wrapping",
        early,
        false,
        false,
        Some("one"),
    );
    widget.add_privmsg("b", "b", "latest live", late, false, false, Some("two"));
    widget.msg_area.scroll_up();
    widget.msg_area.scroll_up();

    let draw = |widget: &mut MessagingUI| {
        let mut terminal = Termbox::init_test(24, 6);
        widget.draw(&mut terminal, &Colors::default(), 0, 0);
        terminal.present();
        crate::test_utils::buffer_str(&terminal.get_front_buffer(), 24, 6)
    };
    let before = draw(&mut widget);
    assert!(before.contains("old view"));
    widget.insert_history(vec![crate::HistoryEntry {
        id: "middle".into(),
        sender: "old".into(),
        recorded_name: None,
        body: "new history row\none more".into(),
        timestamp: middle,
    }]);
    assert_eq!(draw(&mut widget), before);
    widget.resize(20, 6);
    assert!(widget.msg_area.is_scrolled());
}
