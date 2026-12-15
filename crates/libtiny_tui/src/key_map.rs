use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Display};

use serde::de::{MapAccess, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use term_input::{Arrow, FKey, Key};

#[derive(Debug, PartialEq)]
pub(crate) struct KeyMap(HashMap<Key, KeyAction>);

#[derive(Debug, Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KeyAction {
    Cancel,
    Disable,
    Exit,
    ToggleNavigationHelp,

    #[serde(alias = "run_editor")]
    OpenComposer,

    ComposerSend,
    InputFocusToggle,

    TabNext,
    TabPrev,
    TabMoveLeft,
    TabMoveRight,
    TabGoto(char),

    MessagesPageUp,
    MessagesPageDown,
    MessagesScrollUp,
    MessagesScrollDown,
    MessagesScrollChunkUp,
    MessagesScrollChunkDown,
    MessagesScrollTop,
    MessagesScrollBottom,

    Input(char),
    Command(String),
    InputAutoComplete,
    InputNextEntry,
    InputPrevEntry,
    InputSend,
    InputDeletePrevChar,
    InputDeleteNextChar,
    InputDeleteToStart,
    InputDeleteToEnd,
    InputDeletePrevWord,
    InputMoveCursEnd,
    InputMoveCursStart,
    InputMoveCursLeft,
    InputMoveCursRight,
    InputMoveWordLeft,
    InputMoveWordRight,
}

impl Default for KeyMap {
    fn default() -> Self {
        let map = [
            (Key::Esc, KeyAction::Cancel),
            (Key::Ctrl('c'), KeyAction::Exit),
            (Key::Ctrl('s'), KeyAction::ComposerSend),
            (Key::Ctrl('n'), KeyAction::TabNext),
            (Key::Ctrl('p'), KeyAction::TabPrev),
            (Key::ShiftArrow(Arrow::Left), KeyAction::TabPrev),
            (Key::ShiftArrow(Arrow::Right), KeyAction::TabNext),
            (Key::AltArrow(Arrow::Up), KeyAction::MessagesScrollChunkUp),
            (
                Key::AltArrow(Arrow::Down),
                KeyAction::MessagesScrollChunkDown,
            ),
            (Key::AltChar('1'), KeyAction::TabGoto('1')),
            (Key::AltChar('2'), KeyAction::TabGoto('2')),
            (Key::AltChar('3'), KeyAction::TabGoto('3')),
            (Key::AltChar('4'), KeyAction::TabGoto('4')),
            (Key::AltChar('5'), KeyAction::TabGoto('5')),
            (Key::AltChar('6'), KeyAction::TabGoto('6')),
            (Key::AltChar('7'), KeyAction::TabGoto('7')),
            (Key::AltChar('8'), KeyAction::TabGoto('8')),
            (Key::AltChar('9'), KeyAction::TabGoto('9')),
            (Key::AltChar('0'), KeyAction::TabGoto('0')),
            (Key::Ctrl('u'), KeyAction::MessagesPageUp),
            (Key::Ctrl('d'), KeyAction::MessagesPageDown),
            (Key::PageUp, KeyAction::MessagesPageUp),
            (Key::PageDown, KeyAction::MessagesPageDown),
            (Key::ShiftArrow(Arrow::Up), KeyAction::MessagesScrollUp),
            (Key::MouseWheelUp, KeyAction::MessagesScrollUp),
            (Key::ShiftArrow(Arrow::Down), KeyAction::MessagesScrollDown),
            (Key::MouseWheelDown, KeyAction::MessagesScrollDown),
            (Key::Home, KeyAction::MessagesScrollTop),
            (Key::End, KeyAction::MessagesScrollBottom),
            (Key::Tab, KeyAction::InputFocusToggle),
            (Key::Arrow(Arrow::Up), KeyAction::InputPrevEntry),
            (Key::Arrow(Arrow::Down), KeyAction::InputNextEntry),
            (Key::Char('\r'), KeyAction::InputSend),
            (Key::Backspace, KeyAction::InputDeletePrevChar),
            (Key::Ctrl('h'), KeyAction::InputDeletePrevChar),
            (Key::Del, KeyAction::InputDeleteNextChar),
            (Key::Ctrl('a'), KeyAction::InputMoveCursStart),
            (Key::Ctrl('e'), KeyAction::InputMoveCursEnd),
            (Key::Ctrl('k'), KeyAction::InputDeleteToEnd),
            (Key::Ctrl('w'), KeyAction::InputDeletePrevWord),
            (Key::Arrow(Arrow::Left), KeyAction::InputMoveCursLeft),
            (Key::Arrow(Arrow::Right), KeyAction::InputMoveCursRight),
            (Key::CtrlArrow(Arrow::Left), KeyAction::InputMoveWordLeft),
            (Key::CtrlArrow(Arrow::Right), KeyAction::InputMoveWordRight),
        ];
        let hash_map = map.into_iter().collect();
        KeyMap(hash_map)
    }
}

impl KeyMap {
    pub(crate) fn get(&self, key: &Key) -> Option<KeyAction> {
        self.0.get(key).cloned()
    }

    pub(crate) fn load(&mut self, key_map: &KeyMap) {
        self.0.extend(key_map.0.clone())
    }
}

impl<'de> Deserialize<'de> for KeyMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct KeyMapVisitor;

        impl<'de> Visitor<'de> for KeyMapVisitor {
            type Value = KeyMap;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                write!(
                    formatter,
                    "a map of key bindings. ex. `ctrl_a = \"input_move_curs_start\"`"
                )?;
                write!(formatter, "defaults:\n{}", KeyMap::default())
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut key_map = HashMap::new();
                while let Some((key, action)) = map.next_entry::<MappedKey, KeyAction>()? {
                    key_map.insert(key.0, action);
                }
                Ok(KeyMap(key_map))
            }
        }
        deserializer.deserialize_map(KeyMapVisitor)
    }
}

#[derive(Debug)]
pub(crate) struct MappedKey(Key);

impl<'de> Deserialize<'de> for MappedKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct MappedKeyVisitor;

        impl Visitor<'_> for MappedKeyVisitor {
            type Value = MappedKey;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                write!(
                    formatter,
                    "single keys: backspace, del, end, esc, home, pgdown, pgup, tab, up, down, left right, [a-z], [0-9], [f1-f12]. "
                )?;
                write!(
                    formatter,
                    "modifiers with an arrow key, function key, or single characters:  alt, shift, ctrl"
                )
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                if v == "mouse_wheel_up" {
                    return Ok(MappedKey(Key::MouseWheelUp));
                } else if v == "mouse_wheel_down" {
                    return Ok(MappedKey(Key::MouseWheelDown));
                }

                let key_combo = v.split_once('_');
                let single_key = |s: &str| {
                    let mut chars = s.chars();
                    if let (Some(c), None) = (chars.next(), chars.next()) {
                        Ok(c)
                    } else {
                        Err(E::invalid_value(Unexpected::Str(s), &Self))
                    }
                };

                let key = match key_combo {
                    None => match v {
                        "backspace" => Key::Backspace,
                        "del" => Key::Del,
                        "end" => Key::End,
                        "esc" => Key::Esc,
                        "home" => Key::Home,
                        "pgdown" => Key::PageDown,
                        "pgup" => Key::PageUp,
                        "tab" => Key::Tab,
                        "enter" => Key::Char('\r'),
                        other => {
                            if let Some(arrow) = parse_arrow(other) {
                                Key::Arrow(arrow)
                            } else if let Some(f_key) = parse_f_key(other) {
                                Key::FKey(f_key)
                            } else {
                                Key::Char(single_key(other)?)
                            }
                        }
                    },
                    Some((k1, k2)) => match k1 {
                        "alt" => {
                            if let Some(arrow) = parse_arrow(k2) {
                                Key::AltArrow(arrow)
                            } else if let Some(f_key) = parse_f_key(k2) {
                                Key::AltF(f_key)
                            } else {
                                Key::AltChar(single_key(k2)?)
                            }
                        }
                        "ctrl" => {
                            if k2 == "enter" {
                                Key::CtrlEnter
                            } else if let Some(arrow) = parse_arrow(k2) {
                                Key::CtrlArrow(arrow)
                            } else if let Some(f_key) = parse_f_key(k2) {
                                Key::CtrlF(f_key)
                            } else {
                                match single_key(k2)? {
                                    // NOTE: The following special mappings are needed
                                    // because, e.g., `Key::Ctrl('i')` is never generated
                                    // by `term_input` since `ctrl_i` and `tab` send
                                    // identical bytes and hence cannot be distinguished
                                    // in a terminal app. Having the special mapping here
                                    // allows the user to define a working key binding for
                                    // `ctrl_i`, which would otherwise be ignored.
                                    'i' => Key::Tab,
                                    '[' => Key::Esc,
                                    other => Key::Ctrl(other),
                                }
                            }
                        }
                        "shift" => {
                            if let Some(arrow) = parse_arrow(k2) {
                                Key::ShiftArrow(arrow)
                            } else if let Some(f_key) = parse_f_key(k2) {
                                Key::ShiftF(f_key)
                            } else {
                                return Err(E::invalid_value(Unexpected::Str(k2), &Self));
                            }
                        }
                        unexp => return Err(E::invalid_value(Unexpected::Str(unexp), &Self)),
                    },
                };

                Ok(MappedKey(key))
            }
        }

        deserializer.deserialize_str(MappedKeyVisitor)
    }
}

fn parse_arrow(s: &str) -> Option<Arrow> {
    match s {
        "up" => Some(Arrow::Up),
        "down" => Some(Arrow::Down),
        "left" => Some(Arrow::Left),
        "right" => Some(Arrow::Right),
        _ => None,
    }
}

fn parse_f_key(s: &str) -> Option<FKey> {
    match s {
        "f1" => Some(FKey::F1),
        "f2" => Some(FKey::F2),
        "f3" => Some(FKey::F3),
        "f4" => Some(FKey::F4),
        "f5" => Some(FKey::F5),
        "f6" => Some(FKey::F6),
        "f7" => Some(FKey::F7),
        "f8" => Some(FKey::F8),
        "f9" => Some(FKey::F9),
        "f10" => Some(FKey::F10),
        "f11" => Some(FKey::F11),
        "f12" => Some(FKey::F12),
        _ => None,
    }
}

//
// Display implementations, used in error messages.
//

struct KeyDisplay(Key);

struct ArrowDisplay(Arrow);

struct FKeyDisplay(FKey);

impl Display for ArrowDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            match self.0 {
                Arrow::Left => "left",
                Arrow::Right => "right",
                Arrow::Up => "up",
                Arrow::Down => "down",
            }
        )
    }
}

impl Display for FKeyDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            match self.0 {
                FKey::F1 => "f1",
                FKey::F2 => "f2",
                FKey::F3 => "f3",
                FKey::F4 => "f4",
                FKey::F5 => "f5",
                FKey::F6 => "f6",
                FKey::F7 => "f7",
                FKey::F8 => "f8",
                FKey::F9 => "f9",
                FKey::F10 => "f10",
                FKey::F11 => "f11",
                FKey::F12 => "f12",
            }
        )
    }
}

impl Display for KeyDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Key::AltArrow(arrow) => write!(f, "alt_{}", ArrowDisplay(arrow)),
            Key::AltChar(char) => write!(f, "alt_{char}"),
            Key::AltF(fkey) => write!(f, "alt_{}", FKeyDisplay(fkey)),
            Key::Arrow(arrow) => write!(f, "{}", ArrowDisplay(arrow)),
            Key::Backspace => write!(f, "backspace"),
            Key::Char('\r') => write!(f, "enter"),
            Key::Char(char) => write!(f, "{char}"),
            Key::Ctrl(char) => write!(f, "ctrl_{char}"),
            Key::CtrlEnter => write!(f, "ctrl_enter"),
            Key::CtrlArrow(arrow) => write!(f, "ctrl_{}", ArrowDisplay(arrow)),
            Key::CtrlF(fkey) => write!(f, "ctrl_{}", FKeyDisplay(fkey)),
            Key::Del => write!(f, "del"),
            Key::End => write!(f, "end"),
            Key::Esc => write!(f, "esc"),
            Key::FKey(fkey) => write!(f, "{}", FKeyDisplay(fkey)),
            Key::Home => write!(f, "home"),
            Key::PageDown => write!(f, "pgdown"),
            Key::PageUp => write!(f, "pgup"),
            Key::ShiftArrow(arrow) => write!(f, "shift_{}", ArrowDisplay(arrow)),
            Key::ShiftF(fkey) => write!(f, "shift_{}", FKeyDisplay(fkey)),
            Key::Tab => write!(f, "tab"),
            Key::MouseWheelUp => write!(f, "mouse_wheel_up"),
            Key::MouseWheelDown => write!(f, "mouse_wheel_down"),
        }
    }
}

impl Display for KeyMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bindings: BTreeMap<_, _> = self
            .0
            .iter()
            .map(|(&key, action)| (KeyDisplay(key).to_string(), action))
            .collect();
        f.write_str(&toml::to_string(&bindings).map_err(|_| fmt::Error)?)
    }
}

#[test]
fn deser_key() {
    let bindings = [
        ("alt_p", Key::AltChar('p')),
        ("alt_è", Key::AltChar('è')),
        ("alt__", Key::AltChar('_')),
        ("ctrl_/", Key::Ctrl('/')),
        ("ctrl_f2", Key::CtrlF(FKey::F2)),
        ("alt_f2", Key::AltF(FKey::F2)),
        ("shift_f2", Key::ShiftF(FKey::F2)),
        ("shift_left", Key::ShiftArrow(Arrow::Left)),
        ("enter", Key::Char('\r')),
        ("ctrl_enter", Key::CtrlEnter),
    ];
    for (name, key) in bindings {
        let map: KeyMap = toml::from_str(&format!(r#""{name}" = "disable""#)).unwrap();
        assert_eq!(map.get(&key), Some(KeyAction::Disable));
    }
}

#[test]
fn deser_keymap() {
    let s = r#"
    ctrl_a = "input_move_curs_start"
    ctrl_e = { tab_goto = "1" }
    a = { input = "b" }
    b = { command = "clear" }
    mouse_wheel_up = { command = "messages_scroll_up" }
    mouse_wheel_down = { command = "messages_scroll_down" }
    "#;
    let mut expect: HashMap<Key, KeyAction> = HashMap::new();

    expect.insert(Key::Ctrl('a'), KeyAction::InputMoveCursStart);
    expect.insert(Key::Ctrl('e'), KeyAction::TabGoto('1'));
    expect.insert(Key::Char('a'), KeyAction::Input('b'));
    expect.insert(Key::Char('b'), KeyAction::Command("clear".to_string()));
    expect.insert(
        Key::MouseWheelUp,
        KeyAction::Command("messages_scroll_up".to_string()),
    );
    expect.insert(
        Key::MouseWheelDown,
        KeyAction::Command("messages_scroll_down".to_string()),
    );

    let key_map: KeyMap = toml::from_str(s).unwrap();
    assert_eq!(KeyMap(expect), key_map);
}

#[test]
fn deser_defaults() {
    // Check that the defaults we show in errors can be parsed.
    let defaults = KeyMap::default();
    let defaults_str = defaults.to_string();
    let defaults_deser: KeyMap = toml::from_str(&defaults_str).unwrap();
    assert_eq!(defaults, defaults_deser);
}

#[test]
fn default_arrow_bindings_navigate_channels_and_scroll_messages() {
    let keys = KeyMap::default();
    assert_eq!(keys.get(&Key::AltArrow(Arrow::Left)), None);
    assert_eq!(keys.get(&Key::AltArrow(Arrow::Right)), None);
    assert_eq!(
        keys.get(&Key::ShiftArrow(Arrow::Left)),
        Some(KeyAction::TabPrev)
    );
    assert_eq!(
        keys.get(&Key::ShiftArrow(Arrow::Right)),
        Some(KeyAction::TabNext)
    );
    assert_eq!(
        keys.get(&Key::AltArrow(Arrow::Up)),
        Some(KeyAction::MessagesScrollChunkUp)
    );
    assert_eq!(
        keys.get(&Key::AltArrow(Arrow::Down)),
        Some(KeyAction::MessagesScrollChunkDown)
    );
}

#[test]
fn default_composer_and_navigation_help_bindings() {
    let keys = KeyMap::default();
    assert_eq!(keys.get(&Key::Tab), Some(KeyAction::InputFocusToggle));
    assert_eq!(keys.get(&Key::Ctrl('s')), Some(KeyAction::ComposerSend));
    assert_eq!(keys.get(&Key::FKey(FKey::F1)), None);
    assert_eq!(keys.get(&Key::FKey(FKey::F2)), None);
    assert_eq!(keys.get(&Key::Esc), Some(KeyAction::Cancel));
    assert_eq!(keys.get(&Key::Ctrl('x')), None);
    assert_eq!(keys.get(&Key::CtrlEnter), None);
}

#[test]
fn navigation_help_binding_can_be_remapped() {
    let mut keys = KeyMap::default();
    let custom: KeyMap = toml::from_str(
        r#"
        f3 = "toggle_navigation_help"
        shift_right = "disable"
        alt_right = "tab_move_right"
        "#,
    )
    .unwrap();
    keys.load(&custom);

    assert_eq!(keys.get(&Key::FKey(FKey::F2)), None);
    assert_eq!(
        keys.get(&Key::FKey(FKey::F3)),
        Some(KeyAction::ToggleNavigationHelp)
    );
    assert_eq!(
        keys.get(&Key::ShiftArrow(Arrow::Right)),
        Some(KeyAction::Disable)
    );
    assert_eq!(
        keys.get(&Key::AltArrow(Arrow::Right)),
        Some(KeyAction::TabMoveRight)
    );
}

#[test]
fn old_editor_action_name_opens_composer() {
    let map: KeyMap = toml::from_str(r#"f4 = "run_editor""#).unwrap();
    assert_eq!(map.get(&Key::FKey(FKey::F4)), Some(KeyAction::OpenComposer));
}
