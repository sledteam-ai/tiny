use libtiny_common::CommandInfo;
use std::collections::HashSet;
use std::rc::Rc;
use termbox_simple::{TB_BOLD, Termbox};

use crate::config::Colors;
use crate::termbox;

/// Filtering and presentation state for the command completion auxiliary pane.
pub(crate) struct CommandCompletion {
    commands: Rc<[CommandInfo<String>]>,
    matching: Vec<usize>,
    subcommands: bool,
    selected: usize,
}

impl CommandCompletion {
    pub(crate) fn new(commands: Rc<[CommandInfo<String>]>, prefix: &str) -> Option<Self> {
        let mut completion = Self {
            commands,
            matching: Vec::new(),
            subcommands: false,
            selected: 0,
        };
        completion.update(prefix).then_some(completion)
    }

    pub(crate) fn update(&mut self, prefix: &str) -> bool {
        let (parent, prefix) = match prefix.split_once(' ') {
            Some((parent, prefix)) => (Some(parent), prefix.trim_start_matches(' ')),
            None => (None, prefix),
        };
        let subcommands = parent.is_some();
        if self.subcommands != subcommands {
            self.matching.clear();
            self.selected = 0;
            self.subcommands = subcommands;
        }
        let selected_command = self.matching.get(self.selected).copied();

        let mut seen = HashSet::new();
        self.matching = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(idx, command)| {
                let (root, subcommand) =
                    command.name.split_once(' ').unwrap_or((&command.name, ""));
                let label = match parent {
                    None => root,
                    Some(parent) if parent == root && !subcommand.is_empty() => subcommand,
                    Some(_) => return None,
                };
                (label.starts_with(prefix) && seen.insert(label)).then_some(idx)
            })
            .collect();

        if self.matching.is_empty() {
            return false;
        }

        self.selected = selected_command
            .and_then(|selected| self.matching.iter().position(|idx| *idx == selected))
            .unwrap_or_else(|| self.selected.min(self.matching.len() - 1));
        true
    }

    pub(crate) fn select_previous(&mut self) {
        self.selected = if self.selected == 0 {
            self.matching.len() - 1
        } else {
            self.selected - 1
        };
    }

    pub(crate) fn select_next(&mut self) {
        self.selected = (self.selected + 1) % self.matching.len();
    }

    pub(crate) fn selected_insertion(&self) -> &str {
        let index = self.matching[self.selected];
        if self.subcommands {
            &self.commands[index].name
        } else {
            self.label(index)
        }
    }

    fn label(&self, index: usize) -> &str {
        let name = &self.commands[index].name;
        match name.split_once(' ') {
            Some((_, subcommand)) if self.subcommands => subcommand,
            Some((root, _)) => root,
            None => name,
        }
    }

    pub(crate) fn height(&self, parent_height: i32) -> i32 {
        (self.matching.len() as i32 + 2).min((parent_height - 3).max(0))
    }

    #[cfg(test)]
    pub(crate) fn matches(&self) -> Vec<&str> {
        self.matching.iter().map(|idx| self.label(*idx)).collect()
    }

    #[cfg(test)]
    pub(crate) fn selected(&self) -> &str {
        self.label(self.matching[self.selected])
    }

    pub(crate) fn draw(
        &self,
        tb: &mut Termbox,
        colors: &Colors,
        pos_x: i32,
        pos_y: i32,
        width: i32,
        height: i32,
    ) {
        if width <= 0 || height <= 0 {
            return;
        }

        if width <= 2 || height <= 2 {
            return;
        }

        let visible_rows = (height - 2) as usize;
        let content_width = width - 2;
        let sigil = if self.subcommands { "" } else { "/" };
        let command_width = self
            .matching
            .iter()
            .map(|idx| self.label(*idx).len() + 1)
            .max()
            .unwrap_or(0)
            .min((content_width as usize) / 2);
        let first_visible = self.selected.saturating_sub(visible_rows.saturating_sub(1));
        for (row, (match_idx, idx)) in self
            .matching
            .iter()
            .enumerate()
            .skip(first_visible)
            .take(visible_rows)
            .enumerate()
        {
            let command = &self.commands[*idx];
            let label = format!("{sigil}{:<command_width$} ", self.label(*idx));
            let selected = match_idx == self.selected;
            let mut command_style = colors.user_msg;
            let mut summary_style = colors.faded;
            if selected {
                command_style.fg |= TB_BOLD;
                summary_style.fg |= TB_BOLD;
            }
            let x = termbox::print_chars(
                tb,
                pos_x + 1,
                pos_y + 1 + row as i32,
                command_style,
                label.chars().take(content_width as usize),
            );
            if x < pos_x + width - 1 {
                termbox::print_chars(
                    tb,
                    x,
                    pos_y + 1 + row as i32,
                    summary_style,
                    command
                        .summary
                        .chars()
                        .take((pos_x + width - 1 - x) as usize),
                );
            }
        }
    }
}
