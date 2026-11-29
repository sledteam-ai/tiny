//! Initial playback state belongs to the tab instance.

use std::sync::atomic::{AtomicU64, Ordering};

use libtiny_common::ChanNameRef;
use time::Tm;

use super::TUI;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

pub struct HistoryEntry {
    pub id: String,
    pub sender: String,
    pub recorded_name: Option<String>,
    pub body: String,
    pub timestamp: Tm,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryCursor {
    pub oldest_id: Option<String>,
    pub exhausted: bool,
}

pub(crate) enum InitialHistory {
    Requested(u64),
    Loaded(HistoryCursor),
}

impl TUI {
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
        if tab.initial_history.is_none() {
            let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
            if send(request) {
                tab.initial_history = Some(InitialHistory::Requested(request));
            }
        }
    }

    pub(crate) fn insert_history(
        &mut self,
        serv: &str,
        chan: &ChanNameRef,
        request: u64,
        cursor: HistoryCursor,
        entries: Vec<HistoryEntry>,
    ) {
        let Some(index) = self.find_chan_tab_idx(serv, chan) else {
            return;
        };
        let tab = &mut self.tabs[index];
        if matches!(tab.initial_history, Some(InitialHistory::Requested(id)) if id == request) {
            tab.widget.insert_history(entries);
            tab.initial_history = Some(InitialHistory::Loaded(cursor));
        }
    }

    pub(crate) fn history_cursor(&self, serv: &str, chan: &ChanNameRef) -> Option<HistoryCursor> {
        let index = self.find_chan_tab_idx(serv, chan)?;
        match &self.tabs[index].initial_history {
            Some(InitialHistory::Loaded(cursor)) => Some(cursor.clone()),
            _ => None,
        }
    }

    pub(crate) fn has_channel_message(&self, serv: &str, chan: &ChanNameRef, id: &str) -> bool {
        self.find_chan_tab_idx(serv, chan)
            .is_some_and(|index| self.tabs[index].widget.has_message(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{msg_area::Layout, tab::Tab, test_utils::buffer_str};
    use libtiny_common::{MsgSource, MsgTarget, TabStyle};
    use term_input::{Arrow, Event, Key};

    #[test]
    fn initial_playback_starts_at_bottom_and_leaves_tab_activity_unchanged() {
        for layout in [Layout::Compact, Layout::Aligned { max_nick_len: 12 }] {
            let mut tui = TUI::new_test(48, 7);
            tui.set_layout(layout);
            let channel = ChanNameRef::new("#history");
            let other = ChanNameRef::new("#other");
            let server = "local";
            let ts = time::strptime("2024-01-01T00:01:00Z", "%Y-%m-%dT%H:%M:%SZ").unwrap();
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
