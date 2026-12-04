use std::collections::{HashSet, VecDeque};

use super::{Line, MsgArea};
use crate::HistoryCursor;

const BROWSING_LINES: usize = 4096;
const LIVE_LINES: usize = 2048;

impl MsgArea {
    pub(crate) fn progressive_history(&self) -> bool {
        self.progressive
    }

    pub(crate) fn enable_progressive_history(&mut self) {
        if self.progressive {
            return;
        }
        self.progressive = true;
        self.scrollback = self.scrollback.clamp(1, BROWSING_LINES);
        while self.lines.len() > self.scrollback {
            self.drop_oldest();
        }
        self.scroll = self
            .scroll
            .min((self.update_total_visible_lines() - self.height).max(0));
    }

    pub(crate) fn can_request_history(&mut self) -> bool {
        self.reading.is_none()
            && self.lines.len() < self.scrollback
            && self.scroll >= self.update_total_visible_lines() - self.height
    }

    pub(crate) fn pin_history_view(&mut self) {
        self.pinned = !self.lines.is_empty();
    }

    pub(super) fn is_anchored(&self) -> bool {
        self.scroll != 0 || self.pinned
    }

    // Keep the browsing window intact at the cap by starting a separate live
    // tail. Returning to live releases the pinned window.
    pub(super) fn freeze_view(&mut self) {
        let mut view = Self::new(self.width, self.height, self.scrollback, self.layout);
        view.lines = std::mem::take(&mut self.lines);
        view.message_counts = std::mem::take(&mut self.message_counts);
        view.lines_height = self.lines_height.replace(0);
        view.scroll = std::mem::take(&mut self.scroll);
        view.pinned = std::mem::take(&mut self.pinned);
        view.discarded = self.discarded;
        self.reading = Some(Box::new(view));
        self.discarded = true;
    }

    pub(super) fn follow_live(&mut self) {
        let was_reading = self.pinned || self.scroll > 0 || self.reading.is_some();
        self.reading = None;
        self.scroll = 0;
        self.pinned = false;
        if self.progressive && was_reading {
            while self.lines.len() > LIVE_LINES {
                self.drop_oldest();
            }
        }
    }

    pub(crate) fn history_boundary(&self, cursor: &HistoryCursor) -> HistoryCursor {
        let area = self.reading.as_deref().unwrap_or(self);
        if cursor
            .oldest_id
            .as_deref()
            .map_or(!area.discarded, |id| area.has_message(id))
        {
            return cursor.clone();
        }
        HistoryCursor {
            oldest_id: area.lines.iter().find_map(message_id).map(str::to_owned),
            exhausted: false,
        }
    }

    pub(crate) fn prepend_history(&mut self, mut page: Self) -> bool {
        page.lines
            .retain(|line| message_id(line).is_some_and(|id| !self.has_message(id)));
        if self.reading.is_some() || self.lines.len() + page.lines.len() > self.scrollback {
            return false;
        }
        for mut line in page.lines.into_iter().rev() {
            *self
                .message_counts
                .entry(line.identity.as_ref().unwrap().id.clone())
                .or_default() += 1;
            if let Some(height) = &mut self.lines_height {
                *height += line.rendered_height(self.width);
            }
            self.lines.push_front(line);
        }
        true
    }

    pub(crate) fn has_message(&self, id: &str) -> bool {
        self.message_counts.contains_key(id)
    }

    pub(crate) fn history_staging_area(&self) -> Self {
        Self::new(self.width, self.height, usize::MAX, self.layout)
    }

    pub(crate) fn merge_history(&mut self, mut page: Self) {
        // Keep the newest whole utterances that fit. Count replaced live rows
        // against the same budget so trimming history cannot lose live output.
        let mut room = self.scrollback.saturating_sub(self.lines.len());
        let mut kept = page.lines.len();
        while kept > 0 {
            let id = message_id(&page.lines[kept - 1]).unwrap();
            let start = page
                .lines
                .range(..kept)
                .rposition(|line| message_id(line) != Some(id))
                .map_or(0, |index| index + 1);
            let available = room.saturating_add(self.message_counts.get(id).copied().unwrap_or(0));
            let size = kept - start;
            if size > available {
                break;
            }
            room = available - size;
            kept = start;
        }
        page.lines.drain(..kept);

        let returned_ids: HashSet<_> = page
            .lines
            .iter()
            .filter_map(|line| line.identity.as_ref().map(|identity| identity.id.clone()))
            .collect();
        let replacing = |line: &Line| message_id(line).is_some_and(|id| returned_ids.contains(id));
        let width = self.width;
        // A zero offset follows the tail. While browsing, keep a surviving
        // visible row anchored even if the merge changes wrapped rows below it.
        let anchor = if self.scroll == 0 {
            None
        } else {
            let mut below = self.scroll;
            self.lines
                .iter_mut()
                .enumerate()
                .rev()
                .find_map(|(index, line)| {
                    let height = line.rendered_height(width);
                    let anchor = (below < height && !replacing(line)).then_some((index, below));
                    below -= height;
                    anchor
                })
        };

        let mut merged = VecDeque::with_capacity(self.lines.len() + page.lines.len());
        // Merge from the tail. A tie keeps the server page ahead of existing live
        // rows, and preserves the server's ordering within the page.
        for (index, line) in self.lines.drain(..).enumerate().rev() {
            if replacing(&line) {
                continue;
            }
            if let Some(live) = &line.identity {
                while page.lines.back().is_some_and(|line| {
                    line.identity
                        .as_ref()
                        .is_some_and(|history| history.time > live.time)
                }) {
                    merged.push_front(page.lines.pop_back().unwrap());
                }
            }
            if let Some((anchor_index, row_offset)) = anchor
                && anchor_index == index
            {
                let rows_below: i32 = merged
                    .iter_mut()
                    .map(|line| line.rendered_height(width))
                    .sum();
                self.scroll = (rows_below + row_offset).max(0);
            }
            merged.push_front(line);
        }
        page.lines.append(&mut merged);
        self.lines = page.lines;
        let mut height = 0;
        self.message_counts.clear();
        for line in &mut self.lines {
            height += line.rendered_height(width);
            if let Some(identity) = &line.identity {
                *self.message_counts.entry(identity.id.clone()).or_default() += 1;
            }
        }
        self.lines_height = Some(height);
        self.scroll = self.scroll.min((height - self.height).max(0));
    }
}

fn message_id(line: &Line) -> Option<&str> {
    line.identity.as_ref().map(|identity| identity.id.as_ref())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::msg_area::{Layout, MessageIdentity, SegStyle};

    fn append(area: &mut MsgArea, id: &str, text: &str) {
        area.set_message_identity(Some(Rc::new(MessageIdentity::new(id, time::OffsetDateTime::UNIX_EPOCH))));
        area.add_text(text, SegStyle::UserMsg);
        area.flush_line();
    }

    #[test]
    fn live_overflow_preserves_the_visible_head_and_rebases_on_return_to_live() {
        let mut area = MsgArea::new(10, 2, 4, Layout::Compact);
        area.enable_progressive_history();
        append(&mut area, "old", "wrapped head is visible");
        append(&mut area, "next", "next");
        append(&mut area, "live-1", "live-1");
        append(&mut area, "live-2", "live-2");
        area.scroll_top();
        let pinned_offset = area.scroll;
        let cursor = HistoryCursor {
            oldest_id: Some("old".into()),
            exhausted: true,
        };
        append(&mut area, "live-3", "live-3");
        let reading = area.reading.as_ref().unwrap();
        assert_eq!(reading.scroll, pinned_offset);
        assert_eq!(reading.lines.len(), 4);
        assert_eq!(area.history_boundary(&cursor), cursor);

        for id in ["live-4", "live-5", "live-6", "live-7"] {
            append(&mut area, id, id);
        }
        assert_eq!(area.reading.as_ref().unwrap().lines.len(), 4);
        assert_eq!(area.lines.len(), 4);
        area.scroll_bottom();
        assert!(area.reading.is_none());
        assert_eq!(
            area.history_boundary(&cursor),
            HistoryCursor {
                oldest_id: Some("live-4".into()),
                exhausted: false,
            }
        );
    }
}
