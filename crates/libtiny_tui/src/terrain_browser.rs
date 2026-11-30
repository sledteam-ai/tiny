//! Modal Terrain tree. The application owns request routing and correlation.

use std::collections::{HashMap, HashSet};

use libtiny_common::TerrainAction;
use serde::Deserialize;
use term_input::{Arrow, Key};
use termbox_simple::{TB_BOLD, TB_UNDERLINE, Termbox};
use unicode_width::UnicodeWidthChar;

use crate::{config::Colors, navigation_dialog::draw_frame};

#[derive(Debug, Deserialize)]
pub struct TerrainNode {
    pub ulid: String,
    pub name: String,
    pub channel_label: Option<String>,
    pub children: Option<Vec<TerrainNode>>,
}

#[derive(Debug, Deserialize)]
pub struct TerrainInventory {
    pub roots: Vec<TerrainNode>,
    pub occupied: Vec<String>,
}

pub(crate) struct Browser {
    pub(crate) invocation: String,
    pub(crate) server: String,
    inventory: Option<TerrainInventory>,
    error: Option<String>,
    expanded: HashSet<String>,
    pending: HashSet<String>,
    branch_errors: HashMap<String, String>,
    selection: String,
    opening: Option<String>,
    access_error: Option<String>,
    top: usize,
}

struct Row<'a> {
    node: &'a TerrainNode,
    parent: Option<&'a str>,
    depth: usize,
}

impl Browser {
    pub(crate) fn new(invocation: String, server: String) -> Self {
        Self {
            invocation,
            server,
            inventory: None,
            error: None,
            expanded: HashSet::new(),
            pending: HashSet::new(),
            branch_errors: HashMap::new(),
            selection: String::new(),
            opening: None,
            access_error: None,
            top: 0,
        }
    }

    pub(crate) fn set_inventory(&mut self, inventory: Result<TerrainInventory, String>) {
        match inventory {
            Ok(mut inventory) => {
                sort_nodes(&mut inventory.roots);
                for root in &inventory.roots {
                    expand_occupied(root, &inventory.occupied, &mut self.expanded);
                }
                self.selection = inventory
                    .occupied
                    .last()
                    .or_else(|| inventory.roots.first().map(|node| &node.ulid))
                    .cloned()
                    .unwrap_or_default();
                self.inventory = Some(inventory);
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(crate) fn set_subtree(
        &mut self,
        expedition: &str,
        result: Result<Vec<TerrainNode>, String>,
    ) {
        if !self.pending.remove(expedition) {
            return;
        }
        match result {
            Ok(mut children) => {
                sort_nodes(&mut children);
                if let Some(node) = self.inventory.as_mut().and_then(|inventory| {
                    inventory
                        .roots
                        .iter_mut()
                        .find(|node| node.ulid == expedition)
                }) {
                    if children.is_empty() {
                        self.expanded.remove(expedition);
                    }
                    node.children = Some(children);
                }
            }
            Err(error) => {
                self.expanded.remove(expedition);
                self.branch_errors.insert(expedition.to_owned(), error);
            }
        }
    }

    pub(crate) fn disconnected(&mut self, message: &str) {
        if self.opening.take().is_some() {
            self.access_error = Some(message.to_owned());
        }
        if self.inventory.is_none() {
            self.error = Some(message.to_owned());
        }
        for expedition in self.pending.drain() {
            self.expanded.remove(&expedition);
            self.branch_errors.insert(expedition, message.to_owned());
        }
    }

    pub(crate) fn action_send_failed(&mut self, action: TerrainAction) {
        match action {
            TerrainAction::Expand { expedition } => {
                self.set_subtree(&expedition, Err("Unable to request Terrain.".into()));
            }
            TerrainAction::Open { .. } => {
                self.opening = None;
                self.access_error = Some("Unable to request conversation access.".into());
            }
        }
    }

    pub(crate) fn key(&mut self, key: Key) -> Option<TerrainAction> {
        let rows = self.rows();
        let index = rows
            .iter()
            .position(|row| row.node.ulid == self.selection)?;
        let row = &rows[index];
        match key {
            Key::Arrow(Arrow::Up) => {
                self.selection = rows[index.saturating_sub(1)].node.ulid.clone();
            }
            Key::Arrow(Arrow::Down) => {
                self.selection = rows[(index + 1).min(rows.len() - 1)].node.ulid.clone();
            }
            Key::Arrow(Arrow::Left) => {
                let parent = row.parent.map(str::to_owned);
                if !self.expanded.remove(&self.selection)
                    && let Some(parent) = parent
                {
                    self.selection = parent;
                }
            }
            Key::Arrow(Arrow::Right) => {
                let unloaded = row.node.children.is_none();
                if unloaded
                    || row
                        .node
                        .children
                        .as_ref()
                        .is_some_and(|nodes| !nodes.is_empty())
                {
                    self.expanded.insert(self.selection.clone());
                }
                if unloaded && self.pending.insert(self.selection.clone()) {
                    self.branch_errors.remove(&self.selection);
                    return Some(TerrainAction::Expand {
                        expedition: self.selection.clone(),
                    });
                }
            }
            Key::Char('\r') if self.opening.is_none() => {
                let tract = self.selection.clone();
                let label = row
                    .node
                    .channel_label
                    .as_ref()
                    .unwrap_or(&row.node.name)
                    .clone();
                self.opening = Some(tract.clone());
                self.access_error = None;
                return Some(TerrainAction::Open { tract, label });
            }
            _ => {}
        }
        None
    }

    fn rows(&self) -> Vec<Row<'_>> {
        let mut rows = Vec::new();
        if let Some(inventory) = &self.inventory {
            self.append_rows(&mut rows, &inventory.roots, None, 0);
        }
        rows
    }

    fn append_rows<'a>(
        &'a self,
        rows: &mut Vec<Row<'a>>,
        nodes: &'a [TerrainNode],
        parent: Option<&'a str>,
        depth: usize,
    ) {
        for node in nodes {
            rows.push(Row {
                node,
                parent,
                depth,
            });
            if self.expanded.contains(&node.ulid)
                && let Some(children) = &node.children
            {
                self.append_rows(rows, children, Some(&node.ulid), depth + 1);
            }
        }
    }

    pub(crate) fn draw(&mut self, tb: &mut Termbox, colors: &Colors, width: i32, height: i32) {
        if width < 1 || height < 1 {
            return;
        }
        tb.hide_cursor();

        let width = width.min(76);
        let height = height.min(26);
        let pos_x = (tb.width() - width) / 2;
        let pos_y = (tb.height() - height) / 2;
        let framed = width >= 5 && height >= 3;
        let inset = i32::from(framed);
        let style = colors.exit_dialogue;
        if framed {
            draw_frame(tb, style, pos_x, pos_y, width, height);
            draw_text(
                tb,
                pos_x + 2,
                pos_y,
                width - 3,
                " Terrain ",
                style.fg | TB_BOLD,
                style.bg,
            );
        }
        let x = pos_x + inset;
        let y = pos_y + inset;
        let columns = width - 2 * inset;
        let mut capacity = height - 2 * inset;
        if capacity > 1 {
            capacity -= 1;
            let footer = y + capacity;
            fill_row(tb, x, footer, columns, style.fg, style.bg);
            draw_text(
                tb,
                x,
                footer,
                columns,
                "Enter open ↑↓ select ←→ fold Esc close",
                style.fg,
                style.bg,
            );
        }
        let status = if self.opening.is_some() {
            Some("Opening conversation…")
        } else {
            self.access_error.as_deref()
        };
        if let Some(status) = status {
            let status_y = y + (capacity - 1).max(0);
            fill_row(tb, x, status_y, columns, style.fg, style.bg);
            draw_text(tb, x, status_y, columns, status, style.fg, style.bg);
            capacity -= 1;
        }
        let capacity = capacity as usize;
        if capacity == 0 {
            return;
        }
        let rows = self.rows();
        if rows.is_empty() {
            let text = self
                .error
                .as_deref()
                .unwrap_or(if self.inventory.is_some() {
                    "No Terrain to browse."
                } else {
                    "Loading Terrain…"
                });
            for offset in 0..capacity {
                fill_row(tb, x, y + offset as i32, columns, style.fg, style.bg);
            }
            draw_text(tb, x, y, columns, text, style.fg, style.bg);
            return;
        }
        let selection = rows
            .iter()
            .position(|row| row.node.ulid == self.selection)
            .unwrap_or(0);
        let top = self
            .top
            .min(selection)
            .min(rows.len().saturating_sub(capacity))
            .max((selection + 1).saturating_sub(capacity));

        for offset in 0..capacity {
            let y = y + offset as i32;
            let row = rows.get(top + offset);
            let selected = top + offset == selection;
            let (mut fg, bg) = if selected {
                (style.bg | TB_UNDERLINE, style.fg & 0xff)
            } else {
                (style.fg & !TB_BOLD, style.bg)
            };
            if let Some(row) = row {
                let node = row.node;
                if self
                    .inventory
                    .as_ref()
                    .is_some_and(|inv| inv.occupied.contains(&node.ulid))
                {
                    fg |= TB_BOLD;
                }
                fill_row(tb, x, y, columns, fg, bg);
                let marker = match &node.children {
                    Some(children) if children.is_empty() => ' ',
                    _ if self.expanded.contains(&node.ulid) => '▾',
                    _ => '▸',
                };
                let indent = ((row.depth * 2) as i32).min((columns - 3).max(0));
                let status =
                    if self.pending.contains(&node.ulid) && self.expanded.contains(&node.ulid) {
                        Some("Loading…")
                    } else {
                        self.branch_errors.get(&node.ulid).map(String::as_str)
                    };
                if columns > 2 {
                    tb.change_cell(x + indent, y, marker, fg, bg);
                    if status.is_some() {
                        let indicator = if self.pending.contains(&node.ulid) {
                            '…'
                        } else {
                            '!'
                        };
                        tb.change_cell(x + indent + 1, y, indicator, fg, bg);
                    }
                }
                let text_offset = if columns > 2 { indent + 2 } else { 0 };
                let available = columns - text_offset;
                let name_space = if status.is_some() {
                    (available / 2).max(1)
                } else {
                    available
                };
                let name_width = draw_text(tb, x + text_offset, y, name_space, &node.name, fg, bg);
                if let Some(status) = status {
                    let offset = text_offset + name_width + 2;
                    draw_text(tb, x + offset, y, columns - offset, status, fg, bg);
                }
            } else {
                fill_row(tb, x, y, columns, fg, bg);
            }
        }
        if framed {
            if top > 0 {
                tb.change_cell(pos_x + width - 1, pos_y, '↑', style.fg, style.bg);
            }
            if top + capacity < rows.len() {
                tb.change_cell(
                    pos_x + width - 1,
                    pos_y + height - 1,
                    '↓',
                    style.fg,
                    style.bg,
                );
            }
        }
        self.top = top;
    }
}

fn expand_occupied(node: &TerrainNode, occupied: &[String], expanded: &mut HashSet<String>) {
    if let Some(children) = &node.children
        && !children.is_empty()
        && occupied.contains(&node.ulid)
    {
        expanded.insert(node.ulid.clone());
        for child in children {
            expand_occupied(child, occupied, expanded);
        }
    }
}

fn sort_nodes(nodes: &mut [TerrainNode]) {
    nodes.sort_by_cached_key(|node| (node.name.to_lowercase(), node.ulid.clone()));
    for node in nodes {
        if let Some(children) = &mut node.children {
            sort_nodes(children);
        }
    }
}

fn fill_row(tb: &mut Termbox, x: i32, y: i32, width: i32, fg: u16, bg: u16) {
    for col in 0..width {
        tb.change_cell(x + col, y, ' ', fg, bg);
    }
}

fn draw_text(tb: &mut Termbox, x: i32, y: i32, width: i32, text: &str, fg: u16, bg: u16) -> i32 {
    let mut col = 0;
    for ch in text.chars() {
        let ch = if ch.is_control() { '�' } else { ch };
        let cells = UnicodeWidthChar::width(ch).unwrap_or(0) as i32;
        if cells == 0 {
            continue;
        }
        if col + cells > width {
            break;
        }
        tb.change_cell(x + col, y, ch, fg, bg);
        col += cells;
    }
    col
}

impl crate::TUI {
    pub fn open_terrain_browser(&self, invocation: String, server: String) {
        if let Some(tui) = self.inner.upgrade() {
            let mut tui = tui.borrow_mut();
            tui.terrain_browser = Some(Browser::new(invocation, server));
            tui.draw();
        }
    }

    pub fn terrain_browser_server(&self, invocation: &str) -> Option<String> {
        let tui = self.inner.upgrade()?;
        let tui = tui.borrow();
        let browser = tui.terrain_browser.as_ref()?;
        (browser.invocation == invocation).then(|| browser.server.clone())
    }

    pub fn terrain_access_server(&self, invocation: &str, tract: &str) -> Option<String> {
        let tui = self.inner.upgrade()?;
        let tui = tui.borrow();
        let browser = tui.terrain_browser.as_ref()?;
        (browser.invocation == invocation && browser.opening.as_deref() == Some(tract))
            .then(|| browser.server.clone())
    }

    /// Complete the current access action. Success authorizes IRC tab focus.
    pub fn finish_terrain_access(
        &self,
        invocation: &str,
        tract: &str,
        result: Result<(), String>,
    ) -> bool {
        let Some(tui) = self.inner.upgrade() else {
            return false;
        };
        let mut tui = tui.borrow_mut();
        let Some(browser) = &mut tui.terrain_browser else {
            return false;
        };
        if browser.invocation != invocation || browser.opening.as_deref() != Some(tract) {
            return false;
        }
        match result {
            Ok(()) => {
                tui.terrain_browser = None;
                true
            }
            Err(error) => {
                browser.opening = None;
                browser.access_error = Some(error);
                tui.draw();
                false
            }
        }
    }

    pub fn terrain_inventory(&self, invocation: &str, result: Result<TerrainInventory, String>) {
        self.update_terrain_browser(|browser| {
            if browser.invocation == invocation {
                browser.set_inventory(result);
            }
        });
    }

    pub fn terrain_subtree(
        &self,
        invocation: &str,
        expedition: &str,
        result: Result<Vec<TerrainNode>, String>,
    ) {
        self.update_terrain_browser(|browser| {
            if browser.invocation == invocation {
                browser.set_subtree(expedition, result);
            }
        });
    }

    pub fn terrain_browser_disconnected(&self, server: &str, message: &str) {
        self.update_terrain_browser(|browser| {
            if browser.server == server {
                browser.disconnected(message);
            }
        });
    }

    fn update_terrain_browser(&self, update: impl FnOnce(&mut Browser)) {
        if let Some(tui) = self.inner.upgrade() {
            let mut tui = tui.borrow_mut();
            if let Some(browser) = &mut tui.terrain_browser {
                update(browser);
                tui.draw();
            }
        }
    }
}

#[cfg(test)]
#[path = "terrain_browser_tests.rs"]
mod tests;
