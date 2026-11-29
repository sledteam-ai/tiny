// Test cases from crossterm

use crate::*;

// NB. crossterm expects to 1Bs for ESC but I think that's not right?
#[test]
fn test_esc_key() {
    assert_eq!(parse_single_event("\x1B".as_bytes()), Event::Key(Key::Esc));
}

#[test]
fn test_alt_key() {
    assert_eq!(
        parse_single_event("\x1Bc".as_bytes()),
        Event::Key(Key::AltChar('c'))
    );
}

#[test]
fn test_left_key() {
    assert_eq!(
        parse_single_event("\x1B[D".as_bytes()),
        Event::Key(Key::Arrow(Arrow::Left))
    );
}

// \x1B[2D = shift-left

#[test]
fn test_del_key() {
    assert_eq!(
        parse_single_event("\x1B[3~".as_bytes()),
        Event::Key(Key::Del)
    );
}

#[test]
fn test_utf8_char() {
    assert_eq!(
        parse_single_event("Ž".as_bytes()),
        Event::Key(Key::Char('Ž'))
    );
}

#[test]
fn test_tab_key() {
    assert_eq!(parse_single_event("\t".as_bytes()), Event::Key(Key::Tab));
}

#[test]
fn test_ctrl_enter_encodings() {
    assert_eq!(
        parse_single_event("\x1B[13;5u".as_bytes()),
        Event::Key(Key::CtrlEnter)
    );
    assert_eq!(
        parse_single_event("\x1B[27;5;13~".as_bytes()),
        Event::Key(Key::CtrlEnter)
    );
    assert_eq!(
        parse_single_event("\x1B[13;5:1u".as_bytes()),
        Event::Key(Key::CtrlEnter)
    );
}

#[test]
fn wheel_reports_decode_in_both_directions() {
    for (report, key) in [
        (b"\x1b[<64;140;23M".as_slice(), Key::MouseWheelUp),
        (b"\x1b[<65;2;10M".as_slice(), Key::MouseWheelDown),
        (b"\x1b[<80;2;10M".as_slice(), Key::MouseWheelUp),
        (b"\x1b[M`!!".as_slice(), Key::MouseWheelUp),
        (b"\x1b[Ma!!".as_slice(), Key::MouseWheelDown),
    ] {
        assert_eq!(parse_single_event(report), Event::Key(key));
    }
}

#[test]
fn mouse_reports_are_framed_without_consuming_following_input() {
    assert_eq!(parse_key_comb(b"\x1b[<64;12;"), None);
    for report in [
        b"\x1b[<0;2;3M".as_slice(),
        b"\x1b[<0;2;3m".as_slice(),
        b"\x1b[<66;2;3M".as_slice(),
    ] {
        let mut buf = report.to_vec();
        buf.extend_from_slice(b"\x1b[<65;2;10M");
        let (event, used) = parse_key_comb(&buf).unwrap();
        assert_eq!(event, Event::Unknown(report.to_vec()));
        assert_eq!(used, report.len());
        assert_eq!(
            parse_single_event(&buf[used..]),
            Event::Key(Key::MouseWheelDown)
        );
    }
}

#[test]
fn repeated_arrows_are_individual_keyboard_events() {
    for (seq, arrow) in [
        (b"\x1bOA", Arrow::Up),
        (b"\x1bOB", Arrow::Down),
        (b"\x1b[A", Arrow::Up),
        (b"\x1b[B", Arrow::Down),
    ] {
        let buf = seq.repeat(3);
        let mut remaining = buf.as_slice();
        for _ in 0..3 {
            let (event, used) = parse_key_comb(remaining).unwrap();
            assert_eq!(event, Event::Key(Key::Arrow(arrow)));
            remaining = &remaining[used..];
        }
        assert!(remaining.is_empty());
    }
}
