//! Present participant labels while retaining transport nicks in tabs and completion.

use std::collections::{BTreeMap, HashMap};

use libtiny_common::{MsgSource, MsgTarget};
use time::OffsetDateTime;

use super::{Notifier, TUI, Tab, Timestamp};

pub(super) struct ManagedParticipants {
    pub(super) server: String,
    labels: HashMap<String, String>,
    musher_colour: u8,
}

impl TUI {
    pub(crate) fn focus_server_tab(&mut self, serv: &str) {
        if let Some(tab_idx) = self.find_serv_tab_idx(serv) {
            self.select_tab(tab_idx);
        }
    }

    pub(crate) fn append_message_line(&mut self, target: &MsgTarget, id: &str, text: &str) -> bool {
        let mut appended = false;
        self.apply_to_target(target, false, &mut |tab: &mut Tab, _| {
            appended |= tab.widget.append_message_line(id, text);
        });
        appended
    }

    pub(crate) fn set_participant_labels(
        &mut self,
        serv: &str,
        labels: &BTreeMap<String, String>,
        musher_colour: u8,
    ) {
        self.participant_labels = Some(ManagedParticipants {
            server: serv.to_owned(),
            labels: labels
                .iter()
                .map(|(nick, label)| (nick.to_ascii_lowercase(), label.clone()))
                .collect(),
            musher_colour,
        });
    }

    pub(super) fn musher_colour(&self, serv: &str) -> Option<u8> {
        self.participant_labels
            .as_ref()
            .filter(|participants| participants.server == serv)
            .map(|participants| participants.musher_colour)
    }

    fn participant_label(&self, serv: &str, nick: &str) -> Option<&str> {
        let participants = self.participant_labels.as_ref()?;
        (participants.server == serv)
            .then(|| participants.labels.get(&nick.to_ascii_lowercase()))
            .flatten()
            .map(String::as_str)
    }

    pub(super) fn display_participant<'a>(&'a self, serv: &str, nick: &'a str) -> &'a str {
        self.participant_label(serv, nick).unwrap_or(nick)
    }

    pub(super) fn tab_nick_eq(&self, serv: &str, nick: &str, other: &str) -> bool {
        nick == other
            || (self
                .participant_labels
                .as_ref()
                .is_some_and(|participants| participants.server == serv)
                && nick.eq_ignore_ascii_case(other))
    }

    /// Returns index of the new tab if a new tab is created.
    pub(crate) fn new_user_tab(&mut self, serv: &str, nick: &str) -> Option<usize> {
        match self.find_user_tab_idx(serv, nick) {
            None => match self.find_last_serv_tab_idx(serv) {
                None => {
                    self.new_server_tab(serv, None);
                    self.new_user_tab(serv, nick)
                }
                Some(tab_idx) => {
                    let alias = self.participant_label(serv, nick).map(str::to_owned);
                    self.new_tab(
                        tab_idx + 1,
                        MsgSource::User {
                            serv: serv.to_owned(),
                            nick: nick.to_owned(),
                        },
                        alias,
                    );
                    if let Some(nick) = self.tabs[tab_idx].widget.get_nick() {
                        let nick = nick.to_owned();
                        let label = self.display_participant(serv, &nick).to_owned();
                        let colour = self.musher_colour(serv);
                        self.tabs[tab_idx + 1].widget.set_nick(nick, &label, colour);
                    }
                    self.tabs[tab_idx + 1].widget.join(nick, nick, None, false);
                    Some(tab_idx + 1)
                }
            },
            Some(_) => None,
        }
    }

    pub(crate) fn add_privmsg(
        &mut self,
        sender: &str,
        msg: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        is_action: bool,
    ) {
        self.add_privmsg_with_channel_label(
            sender, msg, ts, target, highlight, is_action, None, None, None, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_privmsg_with_channel_label(
        &mut self,
        sender: &str,
        msg: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        is_action: bool,
        channel_label: Option<&str>,
        msgid: Option<&str>,
        sender_label: Option<&str>,
        speaker_color: Option<u8>,
    ) {
        // Embedded newlines belong to this one logical message; separate add_privmsg calls must
        // remain separate even when their sender and timestamp match.
        if !is_action && msg.contains('\n') {
            let lines = msg.split('\n').map(str::to_owned).collect::<Vec<_>>();
            self.add_multiline_privmsg_with_channel_label(
                sender,
                &lines,
                ts,
                target,
                highlight,
                channel_label,
                msgid,
                sender_label,
                speaker_color,
            );
            return;
        }

        let mut notifier = if let Some(serv) = target.serv_name() {
            self.get_tab_config(serv, target.chan_or_user_name())
                .notify
                .unwrap_or_default()
        } else {
            Notifier::default()
        };
        let label = sender_label
            .unwrap_or_else(|| {
                self.display_participant(target.serv_name().unwrap_or_default(), sender)
            })
            .to_owned();
        let managed = !matches!(target, MsgTarget::Server { .. })
            && self
                .participant_labels
                .as_ref()
                .is_some_and(|participants| {
                    target.serv_name() == Some(participants.server.as_str())
                });
        self.apply_to_target(target, true, &mut |tab: &mut Tab, _| {
            tab.widget.add_privmsg(
                sender,
                &label,
                msg,
                ts,
                highlight,
                is_action,
                msgid,
                managed,
                speaker_color,
            );
            if tab
                .widget
                .get_nick()
                .is_some_and(|nick| !nick.eq_ignore_ascii_case(sender))
            {
                notifier.notify_privmsg(&label, msg, target, highlight, channel_label);
            }
        });
    }

    pub(crate) fn add_multiline_privmsg(
        &mut self,
        sender: &str,
        lines: &[String],
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
    ) {
        self.add_multiline_privmsg_with_channel_label(
            sender, lines, ts, target, highlight, None, None, None, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_multiline_privmsg_with_channel_label(
        &mut self,
        sender: &str,
        lines: &[String],
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        channel_label: Option<&str>,
        msgid: Option<&str>,
        sender_label: Option<&str>,
        speaker_color: Option<u8>,
    ) {
        let mut notifier = if let Some(serv) = target.serv_name() {
            self.get_tab_config(serv, target.chan_or_user_name())
                .notify
                .unwrap_or_default()
        } else {
            Notifier::default()
        };
        let label = sender_label
            .unwrap_or_else(|| {
                self.display_participant(target.serv_name().unwrap_or_default(), sender)
            })
            .to_owned();
        let managed = !matches!(target, MsgTarget::Server { .. })
            && self
                .participant_labels
                .as_ref()
                .is_some_and(|participants| {
                    target.serv_name() == Some(participants.server.as_str())
                });
        self.apply_to_target(target, true, &mut |tab: &mut Tab, _| {
            tab.widget.add_multiline_privmsg(
                sender,
                &label,
                lines,
                ts,
                highlight,
                msgid,
                managed,
                speaker_color,
            );
            if tab
                .widget
                .get_nick()
                .is_some_and(|nick| !nick.eq_ignore_ascii_case(sender))
            {
                for line in lines {
                    notifier.notify_privmsg(&label, line, target, highlight, channel_label);
                }
            }
        });
    }

    pub(crate) fn add_nick(&mut self, nick: &str, ts: Option<OffsetDateTime>, target: &MsgTarget) {
        let ignore = self
            .get_tab_config(
                target.serv_name().unwrap_or_default(),
                target.chan_or_user_name(),
            )
            .ignore
            .unwrap_or_default();

        let label = self
            .display_participant(target.serv_name().unwrap_or_default(), nick)
            .to_owned();
        self.apply_to_target(target, false, &mut |tab: &mut Tab, _| {
            tab.widget
                .join(nick, &label, ts.map(Timestamp::from), ignore);
        });
    }

    pub(crate) fn remove_nick(&mut self, nick: &str, ts: Option<OffsetDateTime>, target: &MsgTarget) {
        let ignore = self
            .get_tab_config(
                target.serv_name().unwrap_or_default(),
                target.chan_or_user_name(),
            )
            .ignore
            .unwrap_or_default();

        let label = self
            .display_participant(target.serv_name().unwrap_or_default(), nick)
            .to_owned();
        self.apply_to_target(target, false, &mut |tab: &mut Tab, _| {
            tab.widget
                .part(nick, &label, ts.map(Timestamp::from), ignore);
        });
    }

    pub(crate) fn rename_nick(
        &mut self,
        old_nick: &str,
        new_nick: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
    ) {
        let serv = target.serv_name().unwrap_or_default();
        let old_label = self.participant_label(serv, old_nick);
        let new_label = self.participant_label(serv, new_nick);
        let keeps_role_key = old_label.is_some() || new_label.is_some();
        let old_label = old_label.unwrap_or(old_nick).to_owned();
        let new_label = new_label.unwrap_or(new_nick).to_owned();
        self.apply_to_target(target, false, &mut |tab: &mut Tab, _| {
            tab.widget.nick(
                old_nick,
                new_nick,
                &old_label,
                &new_label,
                Timestamp::from(ts),
            );
            if keeps_role_key {
                return;
            }
            tab.update_source(&|src: &mut MsgSource| {
                if let MsgSource::User { ref mut nick, .. } = *src {
                    nick.clear();
                    nick.push_str(new_nick);
                }
            });
        });
    }

    pub(crate) fn set_nick(&mut self, serv: &str, new_nick: &str) {
        let target = MsgTarget::AllServTabs { serv };
        let label = self.display_participant(serv, new_nick).to_owned();
        let colour = self.musher_colour(serv);
        self.apply_to_target(&target, false, &mut |tab: &mut Tab, _| {
            tab.widget.set_nick(new_nick.to_owned(), &label, colour)
        });
    }
}
