use std::mem;

use super::{Line, MessageIdentity, MsgArea, SegStyle};
use crate::line_split::LineType;

impl MsgArea {
    /// Used to force a line to be aligned.
    pub(crate) fn set_current_line_alignment(&mut self) {
        let msg_padding = self.layout.msg_padding();
        self.line_buf.set_type(LineType::AlignedMsg { msg_padding });
    }

    pub(crate) fn add_text(&mut self, str: &str, style: SegStyle) {
        self.line_buf.add_text(str, style);
    }

    pub(crate) fn set_message_identity(&mut self, identity: Option<std::rc::Rc<MessageIdentity>>) {
        self.line_buf.identity = identity;
    }

    pub(crate) fn append_message_line(&mut self, id: &str, text: &str) -> bool {
        let Some(identity) = self
            .lines
            .back()
            .and_then(|line| line.identity.as_ref())
            .filter(|identity| identity.id.as_ref() == id)
            .cloned()
        else {
            return false;
        };
        self.add_text(text, SegStyle::UserMsg);
        self.set_message_identity(Some(identity));
        self.flush_line();
        true
    }

    #[cfg(test)]
    pub(crate) fn message_ids(&self) -> Vec<Option<&str>> {
        self.lines
            .iter()
            .map(|line| line.identity.as_ref().map(|identity| identity.id.as_ref()))
            .collect()
    }

    pub(crate) fn flush_line(&mut self) -> usize {
        let line_height = self.line_buf.rendered_height(self.width);
        self.reserve_lines(1);
        if let Some(identity) = &self.line_buf.identity {
            *self.message_counts.entry(identity.id.clone()).or_default() += 1;
        }
        self.lines
            .push_back(mem::replace(&mut self.line_buf, Line::new()));
        if self.scroll != 0 || self.pinned {
            self.scroll += line_height;
        }
        if let Some(ref mut total_height) = self.lines_height {
            *total_height += line_height;
        }
        self.lines.len() - 1
    }

    pub(crate) fn reserve_lines(&mut self, count: usize) {
        while self.lines.len().saturating_add(count) > self.scrollback && !self.lines.is_empty() {
            if self.progressive && self.is_anchored() {
                self.freeze_view();
                break;
            }
            self.drop_oldest();
        }
    }

    pub(super) fn drop_oldest(&mut self) {
        let id = self.lines.front().and_then(|line| line.identity.clone());
        loop {
            let mut removed = self.lines.pop_front().unwrap();
            if let Some(total) = &mut self.lines_height {
                *total -= removed.rendered_height(self.width);
            }
            self.discarded = true;
            let Some(identity) = &id else { break };
            let count = self.message_counts.get_mut(&identity.id).unwrap();
            *count -= 1;
            if *count == 0 {
                self.message_counts.remove(&identity.id);
            }
            if !self.progressive
                || self
                    .lines
                    .front()
                    .and_then(|line| line.identity.as_ref())
                    .is_none_or(|next| next.id != identity.id)
            {
                break;
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.lines.clear();
        self.message_counts.clear();
        self.scroll = 0;
        self.pinned = false;
        self.reading = None;
        self.discarded = true;
        self.lines_height = Some(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg_area::Layout;

    #[test]
    fn newline_scrolling() {
        let mut msg_area = MsgArea::new(100, 1, usize::MAX, Layout::Compact);
        // Adding a new line when scroll is 0 should not change it
        assert_eq!(msg_area.scroll, 0);
        msg_area.add_text("line1", SegStyle::UserMsg);
        msg_area.flush_line();
        assert_eq!(msg_area.scroll, 0);

        msg_area.add_text("line2", SegStyle::UserMsg);
        msg_area.flush_line();
        assert_eq!(msg_area.scroll, 0);

        msg_area.scroll_up();
        assert_eq!(msg_area.scroll, 1);
        msg_area.add_text("line3", SegStyle::UserMsg);
        msg_area.flush_line();
        assert_eq!(msg_area.scroll, 2);
    }

    #[test]
    fn test_max_lines() {
        // Can't show more than 3 lines.
        let mut msg_area = MsgArea::new(100, 1, 3, Layout::Compact);
        msg_area.add_text("first", SegStyle::UserMsg);
        msg_area.flush_line();
        msg_area.add_text("second", SegStyle::UserMsg);
        msg_area.flush_line();
        msg_area.add_text("third", SegStyle::UserMsg);
        msg_area.flush_line();
        assert_eq!(msg_area.lines.len(), 3);
        msg_area.add_text("fourth", SegStyle::UserMsg);
        // Will pop out "first" line
        msg_area.flush_line();
        assert_eq!(msg_area.lines.len(), 3);
        assert_eq!(msg_area.update_total_visible_lines(), 3);
    }
}
