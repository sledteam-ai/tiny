use super::*;
use time::macros::datetime;

#[test]
fn message_ids_remain_on_buffered_utterances_and_stay_out_of_line_text() {
    let mut widget = MessagingUI::new(80, 10, 10, Layout::Compact);
    let ts = datetime!(2024-01-01 12:30 UTC);
    widget.add_privmsg(
        "alice",
        "Alice",
        "same",
        ts,
        false,
        false,
        Some("one"),
        false,
        None,
    );
    widget.add_privmsg(
        "alice",
        "Alice",
        "same",
        ts,
        false,
        false,
        Some("two"),
        false,
        None,
    );
    widget.add_multiline_privmsg(
        "alice",
        "Alice",
        &["first".into(), "".into(), "  last  ".into()],
        ts,
        false,
        Some("three"),
        false,
        None,
    );
    widget.add_privmsg(
        "bob", "Bob", "ordinary", ts, false, false, None, false, None,
    );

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
    let ts = datetime!(2024-01-01 12:30 UTC);
    widget.add_privmsg(
        "alice",
        "Alice",
        "live",
        ts,
        false,
        false,
        Some("one"),
        false,
        None,
    );
    widget.join("bob", "Bob", Some(ts.into()), false);
    widget.insert_history(
        vec![crate::HistoryEntry {
            id: "one".into(),
            sender: "old".into(),
            speaker_color: None,
            recorded_name: None,
            body: "longer\nthan the buffer".into(),
            timestamp: ts,
        }],
        false,
    );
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
    let early = datetime!(2024-01-01 12:30 UTC);
    let late = datetime!(2024-01-01 12:32 UTC);
    let middle = datetime!(2024-01-01 12:31 UTC);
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
        false,
        None,
    );
    widget.add_privmsg(
        "b",
        "b",
        "latest live",
        late,
        false,
        false,
        Some("two"),
        false,
        None,
    );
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
    widget.insert_history(
        vec![crate::HistoryEntry {
            id: "middle".into(),
            sender: "old".into(),
            speaker_color: None,
            recorded_name: None,
            body: "new history row\none more".into(),
            timestamp: middle,
        }],
        false,
    );
    assert_eq!(draw(&mut widget), before);
    widget.resize(20, 6);
    assert!(widget.msg_area.is_scrolled());
}

#[test]
fn managed_speaker_style_is_shared_by_live_chat_and_playback() {
    use termbox_simple::TB_BOLD;

    let ts = datetime!(2024-01-01 12:30 UTC);
    let colors = Colors::dark();
    let render = |multiline, playback, managed, speaker_color| {
        let mut widget = MessagingUI::new(80, 10, 10, Layout::Compact);
        let body = if multiline { "body\nnext" } else { "body" };
        if playback {
            widget.insert_history(
                vec![crate::HistoryEntry {
                    id: "one".into(),
                    sender: "mushbot".into(),
                    speaker_color,
                    recorded_name: Some("Mushbot".into()),
                    body: body.into(),
                    timestamp: ts,
                }],
                managed,
            );
        } else if multiline {
            widget.add_multiline_privmsg(
                "mushbot",
                "Mushbot",
                &["body".into(), "next".into()],
                ts,
                false,
                None,
                managed,
                speaker_color,
            );
        } else {
            widget.add_privmsg(
                "mushbot",
                "Mushbot",
                body,
                ts,
                false,
                false,
                None,
                managed,
                speaker_color,
            );
        }

        let mut terminal = Termbox::init_test(80, 10);
        widget.draw(&mut terminal, &colors, 0, 0);
        terminal.present();
        let buffer = terminal.get_front_buffer();
        let label = buffer.cells.iter().find(|cell| cell.ch == 'M').unwrap();
        let body = buffer.cells.iter().find(|cell| cell.ch == 'y').unwrap();
        (label.fg, body.fg)
    };

    for multiline in [false, true] {
        let ordinary = render(multiline, false, false, None);
        assert_eq!(ordinary.0 & TB_BOLD, 0);
        for color in [14, 11] {
            let managed = render(multiline, false, true, Some(color));
            assert_eq!(managed, render(multiline, true, true, Some(color)));
            assert_eq!(managed.0, u16::from(color) | TB_BOLD);
            assert_eq!(managed.1, colors.user_msg.fg);
        }
    }
}
