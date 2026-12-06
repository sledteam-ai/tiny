//! Shared message formatting for live conversation and playback.

use std::rc::Rc;

use super::{Layout, MessagingUI, MsgArea, OffsetDateTime, SegStyle, Timestamp};
use crate::{HistoryCursor, HistoryEntry, msg_area::MessageIdentity};

impl MessagingUI {
    pub(crate) fn append_message_line(&mut self, id: &str, text: &str) -> bool {
        self.msg_area.append_message_line(id, text)
    }

    /// Add a new line with the given timestamp (`ts`) if we're not already showing the timestamp.
    ///
    /// In compact layout this adds the indentation for the timestamp column if we're already
    /// showing the timestamp.
    pub(super) fn add_timestamp(&mut self, ts: Timestamp) {
        if let Some(ts_) = self.last_ts {
            if ts_ != ts {
                self.msg_area.add_text(&ts.stamp(), SegStyle::Timestamp);
            } else if self.msg_area.layout().is_aligned() {
                self.msg_area
                    .add_text(Timestamp::BLANK, SegStyle::Timestamp);
            }
        } else {
            self.msg_area.add_text(&ts.stamp(), SegStyle::Timestamp);
        }
        self.last_ts = Some(ts);
    }

    pub(crate) fn show_topic(&mut self, topic: &str, ts: Timestamp) {
        self.add_timestamp(ts);

        self.msg_area.add_text(topic, SegStyle::Topic);

        self.msg_area.flush_line();
    }

    pub(crate) fn add_client_err_msg(&mut self, msg: &str) {
        self.msg_area.add_text(msg, SegStyle::ErrMsg);
        self.msg_area.flush_line();
    }

    pub(crate) fn add_client_notify_msg(&mut self, msg: &str) {
        self.msg_area.add_text(msg, SegStyle::Faded);
        self.msg_area.flush_line();
    }

    pub(crate) fn add_client_msg(&mut self, msg: &str) {
        self.msg_area.add_text(msg, SegStyle::UserMsg);
        self.msg_area.flush_line();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_privmsg(
        &mut self,
        sender: &str,
        label: &str,
        msg: &str,
        ts: OffsetDateTime,
        highlight: bool,
        is_action: bool,
        msgid: Option<&str>,
        managed: bool,
        speaker_color: Option<u8>,
    ) {
        // Some bridges expose nicks only through chat. Keep completion working there.
        self.nicks.insert(sender);
        self.add_timestamp(ts.into());
        let nick_style = SegStyle::NickColor(self.get_nick_color(sender), managed, speaker_color);
        let identity = msgid.map(|id| Rc::new(MessageIdentity::new(id, ts)));
        self.msg_area
            .write_chat(label, msg, nick_style, highlight, is_action, identity);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_multiline_privmsg(
        &mut self,
        sender: &str,
        label: &str,
        lines: &[String],
        ts: OffsetDateTime,
        highlight: bool,
        msgid: Option<&str>,
        managed: bool,
        speaker_color: Option<u8>,
    ) {
        self.nicks.insert(sender);
        self.add_timestamp(ts.into());
        let nick_style = SegStyle::NickColor(self.get_nick_color(sender), managed, speaker_color);
        let identity = msgid.map(|id| Rc::new(MessageIdentity::new(id, ts)));
        if self.msg_area.progressive_history() {
            self.msg_area.reserve_lines(lines.len() + 1);
        }
        self.msg_area.write_multiline_chat(
            label,
            lines.iter().map(String::as_str),
            nick_style,
            highlight,
            identity,
        );
    }

    pub(crate) fn add_msg(&mut self, msg: &str, ts: Timestamp) {
        self.add_timestamp(ts);
        self.msg_area.add_text(msg, SegStyle::UserMsg);
        self.msg_area.flush_line();
    }

    pub(crate) fn add_err_msg(&mut self, msg: &str, ts: Timestamp) {
        self.add_timestamp(ts);
        self.msg_area.add_text(msg, SegStyle::ErrMsg);
        self.msg_area.flush_line();
    }

    pub(crate) fn clear(&mut self) {
        self.msg_area.clear();
        self.last_activity_line = None;
        self.last_ts = None;
    }

    pub(super) fn get_nick_color(&self, sender: &str) -> usize {
        // Anything works as long as it's fast
        let mut hash: usize = 5381;
        for c in sender.chars() {
            hash = hash.wrapping_mul(33).wrapping_add(c as usize);
        }
        hash
    }
}

impl MessagingUI {
    pub(crate) fn insert_history(&mut self, entries: Vec<HistoryEntry>, managed: bool) {
        let page = self.format_history(entries, managed);
        let old_tail = self.msg_area.num_lines().checked_sub(1);
        self.msg_area.merge_history(page);
        self.update_history_activity(old_tail);
    }

    pub(crate) fn prepend_history(&mut self, entries: Vec<HistoryEntry>, managed: bool) -> bool {
        let page = self.format_history(entries, managed);
        let old_tail = self.msg_area.num_lines().checked_sub(1);
        if !self.msg_area.prepend_history(page) {
            return false;
        }
        self.update_history_activity(old_tail);
        true
    }

    pub(crate) fn can_request_history(&mut self) -> bool {
        self.msg_area.can_request_history()
    }

    pub(crate) fn pin_history_view(&mut self) {
        self.msg_area.pin_history_view();
    }

    pub(crate) fn enable_progressive_history(&mut self) {
        self.msg_area.enable_progressive_history();
    }

    pub(crate) fn history_boundary(&self, cursor: &HistoryCursor) -> HistoryCursor {
        self.msg_area.history_boundary(cursor)
    }

    fn format_history(&self, entries: Vec<HistoryEntry>, managed: bool) -> MsgArea {
        let mut page = self.msg_area.history_staging_area();
        for entry in entries {
            let identity = Rc::new(MessageIdentity::new(&entry.id, entry.timestamp));
            let timestamp = Timestamp::from(entry.timestamp).stamp();
            let nick_style = SegStyle::NickColor(
                self.get_nick_color(&entry.sender),
                managed,
                entry.speaker_color,
            );
            let label = entry.recorded_name.as_deref().unwrap_or(&entry.sender);
            page.add_text(&timestamp, SegStyle::Timestamp);
            if entry.body.contains('\n') {
                page.write_multiline_chat(
                    label,
                    entry.body.split('\n'),
                    nick_style,
                    false,
                    Some(identity),
                );
            } else {
                page.write_chat(label, &entry.body, nick_style, false, false, Some(identity));
            }
        }
        page
    }

    fn update_history_activity(&mut self, old_tail: Option<usize>) {
        if let Some(activity) = self.last_activity_line.as_mut()
            && Some(activity.line_idx) == old_tail
        {
            // The active activity row is untagged and still at the live tail.
            activity.line_idx = self.msg_area.num_lines() - 1;
        } else {
            self.last_activity_line = None;
        }
    }

    pub(crate) fn has_message(&self, id: &str) -> bool {
        self.msg_area.has_message(id)
    }
}

impl MsgArea {
    fn write_chat(
        &mut self,
        label: &str,
        msg: &str,
        nick_style: SegStyle,
        highlight: bool,
        is_action: bool,
        identity: Option<Rc<MessageIdentity>>,
    ) {
        // actions are /me msgs so they don't show the nick in the nick column, but in the msg
        if is_action {
            let formatted_action = format_nick(self.layout(), "**");
            self.add_text(&formatted_action, SegStyle::UserMsg);
            // separator between nick and msg
            self.add_text("  ", SegStyle::Faded);
            self.add_text(label, nick_style);
            // a space replacing the usual ':'
            self.add_text(" ", SegStyle::UserMsg);
        } else {
            let formatted_nick = format_nick(self.layout(), label);
            self.add_text(&formatted_nick, nick_style);
            // separator between nick and msg
            self.add_text(": ", SegStyle::Faded);
        }

        let msg_style = if highlight {
            SegStyle::Highlight
        } else {
            SegStyle::UserMsg
        };

        self.add_text(msg, msg_style);
        self.set_current_line_alignment();
        self.set_message_identity(identity);
        self.flush_line();
    }

    fn write_multiline_chat<'a>(
        &mut self,
        label: &str,
        lines: impl IntoIterator<Item = &'a str>,
        nick_style: SegStyle,
        highlight: bool,
        identity: Option<Rc<MessageIdentity>>,
    ) {
        let formatted_nick = format_nick(self.layout(), label);
        self.add_text(&formatted_nick, nick_style);
        self.add_text(":", SegStyle::Faded);
        self.set_message_identity(identity.clone());
        self.flush_line();

        let style = if highlight {
            SegStyle::Highlight
        } else {
            SegStyle::UserMsg
        };
        for line in lines {
            self.add_text(line, style);
            self.set_message_identity(identity.clone());
            self.flush_line();
        }
    }
}

fn format_nick(layout: Layout, nick: &str) -> String {
    if let Layout::Aligned { max_nick_len } = layout {
        let mut aligned = format!("{nick:>max_nick_len$.max_nick_len$}");
        if nick.len() > max_nick_len {
            aligned.pop();
            aligned.push('…');
        }
        aligned
    } else {
        nick.to_owned()
    }
}
