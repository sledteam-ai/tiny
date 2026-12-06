//! Playback and pagination state belong to the tab instance.

use std::sync::atomic::{AtomicU64, Ordering};

use libtiny_common::ChanNameRef;
use time::OffsetDateTime;

use super::{TUI, TUIRet};
use crate::key_map::KeyAction;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

pub struct HistoryEntry {
    pub id: String,
    pub sender: String,
    pub speaker_color: Option<u8>,
    pub recorded_name: Option<String>,
    pub body: String,
    pub timestamp: OffsetDateTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryCursor {
    pub oldest_id: Option<String>,
    pub exhausted: bool,
}

#[derive(Default)]
pub(crate) struct TabHistory {
    pending: Option<(u64, Option<String>)>,
    cursor: Option<HistoryCursor>,
    attempted: bool,
    blocked_at: Option<String>,
}

impl TUI {
    pub(crate) fn older_history_input(&mut self, action: KeyAction) -> Option<TUIRet> {
        let tab = &mut self.tabs[self.active_idx];
        if matches!(
            action,
            KeyAction::MessagesPageUp
                | KeyAction::MessagesScrollUp
                | KeyAction::MessagesScrollChunkUp
                | KeyAction::MessagesScrollTop
        ) && tab.history.attempted
            && tab.history.pending.is_none()
            && tab.widget.can_request_history()
            && tab.history.can_fetch(
                tab.history
                    .cursor
                    .as_ref()
                    .map(|cursor| tab.widget.history_boundary(cursor))
                    .as_ref(),
            )
        {
            tab.widget.pin_history_view();
            return Some(TUIRet::OlderHistory(tab.src.clone()));
        }
        None
    }

    pub(crate) fn request_initial_history(
        &mut self,
        serv: &str,
        chan: &ChanNameRef,
        send: impl FnOnce(u64) -> bool,
    ) {
        let Some(index) = self.find_chan_tab_idx(serv, chan) else {
            return;
        };
        let tab = &mut self.tabs[index];
        if !tab.history.attempted {
            tab.history.start(None, |request, _| send(request));
            if tab.history.attempted {
                tab.widget.enable_progressive_history();
            }
        }
    }

    pub(crate) fn insert_history(
        &mut self,
        serv: &str,
        chan: &ChanNameRef,
        request: u64,
        mut cursor: HistoryCursor,
        entries: Vec<HistoryEntry>,
    ) {
        let Some(index) = self.find_chan_tab_idx(serv, chan) else {
            return;
        };
        let managed = self
            .participant_labels
            .as_ref()
            .is_some_and(|participants| participants.server == serv);
        let tab = &mut self.tabs[index];
        if !tab.history.is_pending(request) {
            return;
        }
        let (_, before) = tab.history.pending.take().unwrap();
        if before.is_some() {
            if tab
                .history
                .cursor
                .as_ref()
                .and_then(|cursor| tab.widget.history_boundary(cursor).oldest_id)
                != before
            {
                return;
            }
            if cursor.oldest_id.is_none() {
                if !cursor.exhausted {
                    return;
                }
                cursor.oldest_id = before.clone();
            } else if cursor.oldest_id == before {
                return;
            }
            if !tab.widget.prepend_history(entries, managed) {
                tab.history.blocked_at = before;
                return;
            }
        } else {
            tab.widget.insert_history(entries, managed);
        }
        tab.history.cursor = Some(cursor);
    }

    pub(crate) fn history_cursor(&self, serv: &str, chan: &ChanNameRef) -> Option<HistoryCursor> {
        let index = self.find_chan_tab_idx(serv, chan)?;
        let tab = &self.tabs[index];
        Some(tab.widget.history_boundary(tab.history.cursor.as_ref()?))
    }

    pub(crate) fn request_older_history(
        &mut self,
        serv: &str,
        chan: &ChanNameRef,
        send: impl FnOnce(u64, Option<&str>) -> bool,
    ) {
        let Some(index) = self.find_chan_tab_idx(serv, chan) else {
            return;
        };
        let tab = &mut self.tabs[index];
        if tab.history.pending.is_some() || !tab.widget.can_request_history() {
            return;
        }
        let boundary = tab
            .history
            .cursor
            .as_ref()
            .map(|cursor| tab.widget.history_boundary(cursor));
        if !tab.history.can_fetch(boundary.as_ref()) {
            return;
        }
        let before = boundary
            .as_ref()
            .and_then(|cursor| cursor.oldest_id.as_deref());
        tab.history.start(before, send);
        if tab.history.pending.is_some() {
            tab.widget.enable_progressive_history();
            tab.widget.pin_history_view();
        }
    }

    pub(crate) fn history_failed(&mut self, serv: &str, chan: &ChanNameRef, request: u64) {
        if let Some(index) = self.find_chan_tab_idx(serv, chan)
            && self.tabs[index].history.is_pending(request)
        {
            self.tabs[index].history.pending = None;
        }
    }

    pub(crate) fn cancel_channel_history(&mut self, serv: &str, chan: &ChanNameRef) {
        if let Some(index) = self.find_chan_tab_idx(serv, chan) {
            self.tabs[index].history.end_membership();
        }
    }

    pub(crate) fn cancel_history(&mut self, serv: &str) {
        for tab in &mut self.tabs {
            if matches!(&tab.src, libtiny_common::MsgSource::Chan { serv: server, .. } if server == serv)
            {
                tab.history.end_membership();
            }
        }
    }

    pub(crate) fn has_channel_message(&self, serv: &str, chan: &ChanNameRef, id: &str) -> bool {
        self.find_chan_tab_idx(serv, chan)
            .is_some_and(|index| self.tabs[index].widget.has_message(id))
    }
}

impl TabHistory {
    fn end_membership(&mut self) {
        // The next successful JOIN can fetch anything missed while away.
        self.pending = None;
        self.attempted = false;
        self.blocked_at = None;
    }

    fn can_fetch(&self, boundary: Option<&HistoryCursor>) -> bool {
        !boundary.is_some_and(|cursor| {
            cursor.exhausted || (self.blocked_at.is_some() && self.blocked_at == cursor.oldest_id)
        })
    }

    fn is_pending(&self, request: u64) -> bool {
        self.pending.as_ref().is_some_and(|(id, _)| *id == request)
    }

    fn start(&mut self, before: Option<&str>, send: impl FnOnce(u64, Option<&str>) -> bool) {
        let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        if send(request, before) {
            self.pending = Some((request, before.map(str::to_owned)));
            self.attempted = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{msg_area::Layout, tab::Tab, test_utils::buffer_str};
    use libtiny_common::{MsgSource, MsgTarget, TabStyle};
    use term_input::{Arrow, Event, Key};
    use time::macros::datetime;

    #[test]
    fn initial_playback_starts_at_bottom_and_leaves_tab_activity_unchanged() {
        for layout in [Layout::Compact, Layout::Aligned { max_nick_len: 12 }] {
            let mut tui = TUI::new_test(48, 7);
            tui.set_layout(layout);
            let channel = ChanNameRef::new("#history");
            let other = ChanNameRef::new("#other");
            let server = "local";
            let ts = datetime!(2024-01-01 00:01 UTC);
            let target = MsgTarget::Chan {
                serv: server,
                chan: channel,
            };
            tui.new_chan_tab(server, channel);
            tui.new_chan_tab(server, other);
            tui.focus_chan_tab(server, channel);
            for idx in 0..10 {
                tui.add_msg(&format!("existing-{idx}"), ts, &target);
            }
            tui.focus_chan_tab(server, other);
            let find_history_tab = |tabs: &[Tab]| {
                tabs.iter().position(|tab| matches!(&tab.src, MsgSource::Chan { chan, .. } if chan.as_ref() == channel)).unwrap()
            };
            let idx = find_history_tab(tui.get_tabs());
            let mut token = 0;
            tui.request_initial_history(server, channel, |request| {
                token = request;
                true
            });
            tui.insert_history(
                server,
                channel,
                token,
                HistoryCursor {
                    oldest_id: Some("older".into()),
                    exhausted: true,
                },
                vec![HistoryEntry {
                    speaker_color: None,
                    id: "older".into(),
                    sender: "retired".into(),
                    recorded_name: Some("old name".into()),
                    body: "history text".into(),
                    timestamp: ts,
                }],
            );
            assert!(
                matches!(tui.current_tab(), MsgSource::Chan { chan, .. } if chan.as_ref() == other)
            );
            let tab = &tui.get_tabs()[idx];
            assert!(tab.style == TabStyle::Normal);
            assert_eq!(tab.widget.scroll_offset(), 0);
            assert!(tab.widget.lines_text()[0].contains("old name: history text"));
            tui.focus_chan_tab(server, channel);
            tui.draw();
            let screen = buffer_str(&tui.get_front_buffer(), 48, 7);
            assert!(
                screen.contains("existing-9") && !screen.contains('↑'),
                "{screen}"
            );
            tui.handle_input_event(Event::Key(Key::AltArrow(Arrow::Up)));
            let scrolled = tui.get_tabs()[idx].widget.scroll_offset();
            tui.focus_chan_tab(server, other);
            tui.focus_chan_tab(server, channel);
            tui.request_initial_history(server, channel, |_| {
                panic!("a loaded tab requested twice")
            });
            assert_eq!(tui.get_tabs()[idx].widget.scroll_offset(), scrolled);
        }
    }
}
