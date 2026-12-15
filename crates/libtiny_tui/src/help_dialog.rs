//! Floating command and navigation help. The TUI routes help keys before conversation input.

use libtiny_common::{CommandInfo, MsgSource};
use term_input::{Arrow, Key};
use termbox_simple::{TB_BOLD, Termbox};

use crate::config::{Colors, Style};
use crate::line_split::LineDataCache;
use crate::termbox::print_chars;

const NAVIGATION: &[&str] = &[
    "Default shortcuts",
    "",
    "Tab             open/send prompt composer",
    "Shift+Left      previous Channel",
    "Shift+Right     next Channel",
    "",
    "Alt+Up          scroll chat up",
    "Alt+Down        scroll chat down",
    "",
    "Composer",
    "--------",
    "Enter           newline",
    "Tab             send to chat",
    "Esc             cancel prompt",
    "Ctrl+a          go to start of text",
    "Ctrl+k          delete text from cursor onwards",
    "",
    "Command Line",
    "------------",
    "Enter           send / run command",
    "/               access Sledteam commands",
];

const CLOSE: &str = "Esc — Close";
const NAVIGATION_HELP: &str = "F2 — Navigation help";

#[derive(PartialEq)]
pub(crate) enum HelpTopic {
    Commands(MsgSource),
    Navigation,
}

pub(crate) struct HelpDialog {
    pub(crate) topic: HelpTopic,
    offset: usize,
}

impl HelpDialog {
    pub(crate) fn new(topic: HelpTopic) -> Self {
        Self { topic, offset: 0 }
    }

    pub(crate) fn scroll(&mut self, key: Key) {
        match key {
            Key::Arrow(Arrow::Up) | Key::MouseWheelUp => {
                self.offset = self.offset.saturating_sub(1);
            }
            Key::Arrow(Arrow::Down) | Key::MouseWheelDown => self.offset += 1,
            _ => {}
        }
    }

    pub(crate) fn draw(
        &mut self,
        tb: &mut Termbox,
        colors: &Colors,
        screen_width: i32,
        screen_height: i32,
        commands: &[CommandInfo<String>],
    ) {
        if screen_width < 5 || screen_height < 3 {
            return;
        }

        let (title, lines, footer): (_, Vec<(String, bool)>, &[_]) = match self.topic {
            HelpTopic::Commands(_) => (
                "Command help",
                command_lines(commands),
                &[NAVIGATION_HELP, CLOSE],
            ),
            HelpTopic::Navigation => (
                "Navigation help",
                NAVIGATION
                    .iter()
                    .map(|line| (line.to_string(), false))
                    .collect(),
                &[CLOSE],
            ),
        };
        tb.hide_cursor();
        let content_width = lines
            .iter()
            .map(|(line, _)| line.chars().count())
            .max()
            .unwrap_or(0);
        let width = (content_width.max(footer[0].chars().count()) as i32 + 4).min(screen_width);
        let text_width = width - 4;
        let lines: Vec<_> = lines
            .iter()
            .flat_map(|(line, bold)| {
                let mut layout = LineDataCache::msg_line(text_width, None);
                layout.calculate_height(line.chars(), 0);
                let chars: Vec<_> = line.chars().collect();
                let splits = layout.get_splits().iter().map(|&pos| pos as usize);
                let ends = splits.clone().chain([chars.len()]);
                let starts = std::iter::once(0).chain(splits);
                starts
                    .zip(ends)
                    .map(|(start, end)| {
                        let row: String = chars[start..end].iter().collect();
                        (row.trim().to_owned(), *bold)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();

        let height = (lines.len() as i32 + footer.len() as i32 + 4).min(screen_height);
        let x = (screen_width - width) / 2;
        let y = (screen_height - height) / 2;
        let style = colors.exit_dialogue;
        let bold = Style {
            fg: style.fg | TB_BOLD,
            ..style
        };
        draw_frame(tb, style, x, y, width, height);

        let mut row = |index, text: &str, style| {
            print_chars(
                tb,
                x + 2,
                y + index,
                style,
                text.chars().take(text_width as usize),
            );
        };
        let body_height = (height - footer.len() as i32 - 4).max(0) as usize;
        if height > footer.len() as i32 + 3 {
            row(1, title, bold);
        }
        let max_offset = lines.len().saturating_sub(body_height);
        self.offset = self.offset.min(max_offset);
        for (index, (text, heading)) in lines.iter().skip(self.offset).take(body_height).enumerate()
        {
            row(index as i32 + 2, text, if *heading { bold } else { style });
        }

        let footer_start = height - 1 - footer.len() as i32;
        if footer_start > 1 {
            let rule = if max_offset > 0 && body_height > 0 && text_width >= 13 {
                format!("─ ↑↓ Scroll {}", "─".repeat(text_width as usize - 12))
            } else {
                "─".repeat(text_width as usize)
            };
            row(footer_start - 1, &rule, style);
        }
        for (index, hint) in footer.iter().enumerate() {
            row(footer_start + index as i32, hint, style);
        }
    }
}

fn command_lines(commands: &[CommandInfo<String>]) -> Vec<(String, bool)> {
    let mut sections = vec![None];
    for info in commands {
        if !sections.contains(&info.section) {
            sections.push(info.section);
        }
    }

    let mut lines = Vec::new();
    for section in sections {
        if let Some(heading) = section {
            lines.push((String::new(), false));
            lines.push((heading.to_owned(), true));
        }
        for info in commands.iter().filter(|info| info.section == section) {
            lines.push((format!("{} — {}", info.usage, info.summary), false));
        }
    }
    lines
}

pub(crate) fn draw_frame(
    tb: &mut Termbox,
    style: Style,
    pos_x: i32,
    pos_y: i32,
    width: i32,
    height: i32,
) {
    for y in 0..height {
        for x in 0..width {
            let ch = if x == 0 && y == 0 {
                '┌'
            } else if x == width - 1 && y == 0 {
                '┐'
            } else if x == 0 && y == height - 1 {
                '└'
            } else if x == width - 1 && y == height - 1 {
                '┘'
            } else if y == 0 || y == height - 1 {
                '─'
            } else if x == 0 || x == width - 1 {
                '│'
            } else {
                ' '
            };
            tb.change_cell(pos_x + x, pos_y + y, ch, style.fg, style.bg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_map::KeyMap;
    use crate::test_utils::buffer_str;
    use crate::tui::TUI;
    use term_input::{Event, FKey};

    fn managed_tui(width: u16, height: u16) -> TUI {
        let mut tui = TUI::new_test(width, height);
        let bindings: KeyMap = toml::from_str(r#"f2 = "toggle_navigation_help""#).unwrap();
        tui.load_key_map(&bindings);
        tui
    }

    #[test]
    fn help_windows_share_one_overlay_and_keep_conversation_input() {
        static COMMANDS: [CommandInfo; 1] = [CommandInfo::new(
            "example",
            "/example <name>",
            "A command with a description that wraps in this terminal",
        )];

        let mut tui = managed_tui(36, 11);
        tui.set_command_completions(&COMMANDS);
        tui.new_server_tab("irc.example.org", None);
        tui.next_tab();
        let source = tui.current_tab().clone();
        for index in 0..20 {
            tui.add_client_msg(&format!("conversation line {index}"), &source.to_target());
        }
        tui.handle_input_event(Event::Key(Key::PageUp));
        let render = |tui: &mut TUI| {
            tui.draw();
            buffer_str(&tui.get_front_buffer(), 36, 11)
        };

        tui.handle_input_event(Event::Key(Key::Tab));
        tui.handle_input_event(Event::String("composer draft".into()));
        let conversation = render(&mut tui);
        let scroll = tui.get_tabs()[1].widget.scroll_offset();
        assert!(scroll > 0);
        let f2 = Key::FKey(FKey::F2);

        tui.handle_input_event(Event::Key(f2));
        let navigation = render(&mut tui);
        assert!(navigation.contains("Navigation help"));
        let close_hint = navigation
            .lines()
            .position(|row| row.contains("Esc — Close"))
            .unwrap();
        assert!(
            navigation
                .lines()
                .nth(close_hint - 1)
                .unwrap()
                .contains('─')
        );
        assert!(!navigation.contains("close this help"));
        assert!(!navigation.contains("F2"));
        tui.handle_input_event(Event::Key(f2));
        assert_eq!(render(&mut tui), navigation);
        tui.handle_input_event(Event::Key(Key::Esc));
        assert_eq!(render(&mut tui), conversation);

        tui.open_command_help(source.clone());
        let command = render(&mut tui);
        assert!(command.contains("Command help"));
        assert!(command.contains("/example <name>"));
        let mut footer = command
            .lines()
            .skip_while(|row| !row.contains("F2 — Navigation help"));
        assert!(footer.next().is_some());
        assert!(footer.next().unwrap().contains("Esc — Close"));
        tui.handle_input_event(Event::Key(Key::Esc));
        assert_eq!(render(&mut tui), conversation);

        tui.open_command_help(source.clone());
        tui.handle_input_event(Event::Key(f2));
        assert_eq!(render(&mut tui), navigation);
        tui.handle_input_event(Event::String("ignored paste".into()));
        tui.handle_input_event(Event::Key(Key::Esc));
        assert_eq!(render(&mut tui), conversation);
        assert_eq!(tui.current_tab(), &source);
        assert_eq!(tui.get_tabs()[1].widget.scroll_offset(), scroll);
        assert_eq!(tui.get_tabs()[1].widget.input_focus(), "composer");
        assert!(matches!(
            tui.handle_input_event(Event::Key(Key::Tab)),
            Some(crate::tui::TUIRet::Lines { lines, from })
                if lines == ["composer draft"] && from == source
        ));
    }

    #[test]
    fn small_help_window_scrolls_while_keeping_the_footer_visible() {
        let mut tui = managed_tui(32, 10);
        tui.handle_input_event(Event::Key(Key::FKey(FKey::F2)));
        for _ in 0..25 {
            tui.handle_input_event(Event::Key(Key::Arrow(Arrow::Down)));
            tui.draw();
        }
        let screen = buffer_str(&tui.get_front_buffer(), 32, 10);
        assert!(screen.contains("Sledteam commands"), "{screen}");
        assert!(screen.contains("Esc — Close"));
        assert!(screen.contains("↑↓ Scroll"));
    }
}
