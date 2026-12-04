use libtiny_common::{MsgSource, MsgTarget};
use term_input::{Event, FKey};

use super::*;
use crate::test_utils::buffer_str;
use crate::tui::{TUI, TUIRet};

fn node(name: &str, children: Option<Vec<TerrainNode>>) -> TerrainNode {
    TerrainNode {
        name: name.to_owned(),
        ulid: name.to_owned(),
        channel_label: None,
        children,
    }
}

fn leaf(name: &str) -> TerrainNode {
    node(name, Some(Vec::new()))
}

fn press(tui: &mut TUI, key: Key) -> Option<TUIRet> {
    tui.handle_input_event(Event::Key(key))
}

#[test]
fn tree_merges_roots_sorts_siblings_and_keeps_occupancy_distinct_from_selection() {
    let mut tui = TUI::new_test(40, 9);
    let mut browser = Browser::new("invocation".into(), "test".into());
    browser.set_inventory(Ok(TerrainInventory {
        roots: vec![
            node("Zebra", None),
            node("Independent", Some(vec![leaf("Standalone work")])),
            node(
                "alpha",
                Some(vec![
                    node("Progress", Some(vec![leaf("Review"), leaf("Document")])),
                    node("Backlog", Some(vec![leaf("Stored work")])),
                ]),
            ),
        ],
        occupied: vec!["alpha".into(), "Progress".into()],
    }));
    tui.terrain_browser = Some(browser);
    tui.draw();
    let buffer = tui.get_front_buffer();
    let text = buffer_str(&buffer, 40, 9);
    assert!(text.contains("│▾ alpha"), "{text}");
    assert!(text.contains("│  ▸ Backlog"), "{text}");
    assert!(text.contains("│  ▾ Progress"), "{text}");
    let start = text.find("Document").unwrap();
    assert!(start < text.find("Review").unwrap());
    assert!(text.contains("│      Document"), "{text}");
    assert!(text.contains("│▸ Independent"), "{text}");
    assert!(!text.contains("Stored work"));
    assert!(!text.contains("Standalone work"));

    let colors = Colors::default();
    let expedition = buffer.cells[40 + 3];
    let selected_trail = buffer.cells[3 * 40 + 5];
    let unoccupied = buffer.cells[2 * 40 + 5];
    assert_eq!(expedition.fg & TB_BOLD, TB_BOLD);
    assert_eq!(selected_trail.fg & TB_BOLD, TB_BOLD);
    assert_eq!(unoccupied.fg & TB_BOLD, 0);
    assert_eq!(expedition.bg, colors.exit_dialogue.bg);
    assert_eq!(unoccupied.bg, expedition.bg);
    assert_ne!(selected_trail.bg, expedition.bg);

    press(&mut tui, Key::Arrow(Arrow::Up));
    tui.draw();
    let buffer = tui.get_front_buffer();
    assert_eq!(buffer.cells[2 * 40 + 5].fg & TB_BOLD, 0);
    assert_eq!(buffer.cells[2 * 40 + 5].bg, selected_trail.bg);
    assert_eq!(buffer.cells[3 * 40 + 5].fg & TB_BOLD, TB_BOLD);
    assert_eq!(buffer.cells[3 * 40 + 5].bg, expedition.bg);
    assert!(press(&mut tui, Key::Arrow(Arrow::Right)).is_none());
    tui.draw();
    assert!(buffer_str(&tui.get_front_buffer(), 40, 9).contains("Stored work"));
    press(&mut tui, Key::Arrow(Arrow::Left));
    press(&mut tui, Key::Arrow(Arrow::Left));
    let browser = tui.terrain_browser.as_ref().unwrap();
    assert_eq!(browser.selection, "alpha");
    assert!(!browser.expanded.contains("Backlog"));
}

#[test]
fn lazy_expansion_is_cached_and_the_viewport_tracks_selection_on_resize() {
    let mut tui = TUI::new_test(36, 5);
    let mut browser = Browser::new("session".into(), "test".into());
    browser.set_inventory(Ok(TerrainInventory {
        roots: (0..8)
            .rev()
            .map(|i| node(&format!("Camp {i}"), None))
            .collect(),
        occupied: Vec::new(),
    }));
    tui.terrain_browser = Some(browser);
    for _ in 0..7 {
        press(&mut tui, Key::Arrow(Arrow::Down));
    }
    tui.draw();
    let text = buffer_str(&tui.get_front_buffer(), 36, 5);
    assert!(text.contains("Camp 7"));
    assert!(!text.contains("Camp 0"));
    assert!(matches!(press(&mut tui, Key::Arrow(Arrow::Right)),
        Some(TUIRet::Terrain { invocation, action: TerrainAction::Expand { expedition } }) if invocation == "session" && expedition == "Camp 7"
    ));
    press(&mut tui, Key::Arrow(Arrow::Left));
    assert!(press(&mut tui, Key::Arrow(Arrow::Right)).is_none());
    tui.draw();
    assert!(buffer_str(&tui.get_front_buffer(), 36, 5).contains("Loading"));
    tui.terrain_browser
        .as_mut()
        .unwrap()
        .set_subtree("Camp 7", Ok(vec![leaf("Side trail")]));
    press(&mut tui, Key::Arrow(Arrow::Down));
    tui.draw();
    assert!(buffer_str(&tui.get_front_buffer(), 36, 5).contains("Side trail"));

    for size in 0..5 {
        tui.set_size(size, size);
        tui.draw();
    }
    tui.set_size(45, 15);
    let text = buffer_str(&tui.get_front_buffer(), 45, 15);
    assert!(text.contains("Camp 0") && text.contains("Side trail"));
    press(&mut tui, Key::Arrow(Arrow::Left));
    press(&mut tui, Key::Arrow(Arrow::Left));
    assert!(press(&mut tui, Key::Arrow(Arrow::Right)).is_none());
    tui.draw();
    assert!(buffer_str(&tui.get_front_buffer(), 45, 15).contains("Side trail"));
}

#[test]
fn dismissal_restores_tab_scrollback_and_composer_draft() {
    let mut tui = TUI::new_test(45, 12);
    let sledteam_keys = yaml_serde::from_str("alt_left: tab_prev\nalt_right: tab_next").unwrap();
    tui.load_key_map(&sledteam_keys);
    tui.new_server_tab("test", None);
    tui.new_server_tab("other", None);
    tui.next_tab();
    for i in 0..30 {
        tui.add_msg(
            &format!("message {i}"),
            time::OffsetDateTime::UNIX_EPOCH,
            &MsgTarget::CurrentTab,
        );
    }
    press(&mut tui, Key::Tab);
    tui.handle_input_event(Event::String("first draft\nsecond draft".into()));
    press(&mut tui, Key::AltArrow(Arrow::Up));
    tui.draw();
    let baseline = tui.get_front_buffer();
    let scroll = tui.get_tabs()[1].widget.scroll_offset();
    assert!(scroll > 0);

    tui.terrain_browser = Some(Browser::new("session".into(), "test".into()));
    tui.draw();
    assert!(buffer_str(&tui.get_front_buffer(), 45, 12).contains("Loading Terrain"));
    for key in [
        Key::AltArrow(Arrow::Right),
        Key::AltArrow(Arrow::Down),
        Key::MouseWheelDown,
        Key::FKey(FKey::F2),
        Key::Char('x'),
        Key::Tab,
    ] {
        assert!(press(&mut tui, key).is_none());
    }
    tui.handle_input_event(Event::String("ignored\npaste".into()));
    press(&mut tui, Key::Esc);
    assert!(tui.terrain_browser.is_none());
    assert_eq!(
        tui.current_tab(),
        &MsgSource::Serv {
            serv: "test".into()
        }
    );
    assert_eq!(tui.get_tabs()[1].widget.scroll_offset(), scroll);
    tui.draw();
    assert!(tui.get_front_buffer().cells == baseline.cells);
    assert!(matches!(
        press(&mut tui, Key::Tab),
        Some(TUIRet::Lines { lines, .. }) if lines == ["first draft", "second draft"]
    ));

    press(&mut tui, Key::AltArrow(Arrow::Right));
    assert_eq!(tui.current_tab().serv_name(), "other");
    press(&mut tui, Key::AltArrow(Arrow::Left));
    assert_eq!(tui.current_tab().serv_name(), "test");
}
