//! UI event handling

#[path = "ui_participants.rs"]
mod participants;

use crate::cmd::run_cmd;
use crate::config;
use crate::sledserv::{PendingRequests, catalogue, hike};
use crate::sledteam_session::SledteamSession;
use libtiny_client::Client;
use libtiny_common::{ChanNameRef, MsgSource, MsgTarget, TabStyle};
use libtiny_logger::Logger;
use libtiny_tui::config::TabConfig;
use libtiny_tui::{HistoryCursor, HistoryEntry, TUI};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use time::OffsetDateTime;
use tokio::sync::{mpsc, watch};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
#[path = "terrain_browser.rs"]
pub(crate) mod terrain_browser;

macro_rules! delegate {
    ( $name:ident ( $( $x:ident: $t:ty, )* )) => {
        pub(crate) fn $name(&self, $($x: $t,)*) {
            self.ui.$name( $( $x, )* );
            if let Some(logger) = &self.logger {
                logger.$name( $( $x, )* );
            }
        }
    }
}

macro_rules! delegate_ui {
    ( $name:ident ( $( $x:ident: $t:ty, )* ) $(->$ret:ty )? ) => {
        pub(crate) fn $name(&self, $($x: $t,)*) $(-> $ret)? {
            self.ui.$name( $( $x, )* )
        }
    }
}

#[derive(Clone)]
pub(crate) struct UI {
    ui: TUI,
    logger: Option<Logger>,
    pub(crate) sledserv_requests: PendingRequests,
    pub(crate) catalogues: catalogue::Catalogues,
    pub(crate) camp_arrival: crate::camp_arrival::Arrival,
    pub(crate) joins: crate::joins::JoinIntents,
    intentional_shutdowns: Rc<RefCell<HashSet<String>>>,
    sledteam_session: SledteamSession,
    managed_server: Option<String>,
    pub(crate) presentation: Option<crate::presentation_cue::Context>,
    closing: watch::Sender<bool>,
}

impl UI {
    pub(crate) fn new(ui: TUI, logger: Option<Logger>, sledteam_session: SledteamSession) -> UI {
        UI {
            ui,
            logger,
            sledserv_requests: PendingRequests::default(),
            catalogues: catalogue::Catalogues::default(),
            camp_arrival: crate::camp_arrival::Arrival::default(),
            joins: crate::joins::JoinIntents::default(),
            intentional_shutdowns: Rc::new(RefCell::new(HashSet::new())),
            sledteam_session,
            managed_server: None,
            presentation: None,
            closing: watch::Sender::new(false),
        }
    }

    pub(crate) fn is_managed_server(&self, serv: &str) -> bool {
        self.managed_server.as_deref() == Some(serv)
    }

    pub(crate) fn is_terrain(&self, serv: &str, channel: &ChanNameRef) -> bool {
        self.is_managed_server(serv) && self.sledteam_session.is_terrain(channel)
    }

    pub(crate) fn take_startup_focus(&self, serv: &str, channel: &ChanNameRef) -> Option<bool> {
        self.uses_session(serv)
            .then(|| self.sledteam_session.take_startup_focus(channel))
            .flatten()
    }

    pub(crate) fn take_initial_camp_hint(&self, serv: &str, channel: &ChanNameRef) -> bool {
        self.uses_session(serv) && self.sledteam_session.take_initial_camp_hint(channel)
    }

    delegate_ui!(subscribe_focus() -> Option<mpsc::UnboundedReceiver<MsgSource>>);
    delegate_ui!(history_failed(serv: &str, chan: &ChanNameRef, request: u64,));
    delegate_ui!(cancel_history(serv: &str,));
    delegate_ui!(cancel_channel_history(serv: &str, chan: &ChanNameRef,));
    delegate_ui!(insert_history(
        serv: &str,
        chan: &ChanNameRef,
        request: u64,
        cursor: HistoryCursor,
        entries: Vec<HistoryEntry>,
    ));
    delegate_ui!(has_channel_message(serv: &str, chan: &ChanNameRef, id: &str,) -> bool);

    pub(crate) fn request_initial_history(
        &self,
        serv: &str,
        chan: &ChanNameRef,
        send: impl FnOnce(u64) -> bool,
    ) {
        self.ui.request_initial_history(serv, chan, send);
    }

    pub(crate) fn request_older_history(
        &self,
        serv: &str,
        chan: &ChanNameRef,
        send: impl FnOnce(u64, Option<&str>) -> bool,
    ) {
        self.ui.request_older_history(serv, chan, send);
    }

    pub(crate) fn new_server_tab(&self, serv_name: &str, alias: Option<String>) {
        self.ui.new_server_tab(serv_name, alias);
        if self.is_managed_server(serv_name) {
            self.ui.focus_server_tab(serv_name);
        }
        if let Some(logger) = &self.logger {
            logger.new_server_tab(serv_name);
        }
    }

    pub(crate) fn new_chan_tab(&self, serv: &str, chan: &ChanNameRef) {
        self.ui
            .new_chan_tab_with_alias(serv, chan, Some(self.display_channel(serv, chan)));
        if let Some(logger) = &self.logger {
            logger.new_chan_tab(serv, chan);
        }
    }
    delegate_ui!(focus_chan_tab(serv: &str, chan: &ChanNameRef,));
    pub(crate) fn close_chan_tab(&self, serv: &str, chan: &ChanNameRef) {
        catalogue::invalidate_channel(self, serv, chan);
        self.ui.close_chan_tab(serv, chan);
        if let Some(logger) = &self.logger {
            logger.close_chan_tab(serv, chan);
        }
    }

    delegate_ui!(open_command_help(source: MsgSource,));
    delegate_ui!(set_channel_commands(serv: &str, chan: &ChanNameRef, commands: &[libtiny_common::CommandInfo<String>],));
    delegate!(add_client_msg(msg: &str, target: &MsgTarget,));
    delegate!(add_msg(msg: &str, ts: OffsetDateTime, target: &MsgTarget,));
    pub(crate) fn add_mention(
        &self,
        msg: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
        managed_terrain: bool,
    ) {
        if managed_terrain {
            self.ui.add_msg(msg, ts, target);
        } else {
            self.add_msg(msg, ts, target);
        }
    }

    pub(crate) fn add_privmsg(
        &self,
        sender: &str,
        msg: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        is_action: bool,
    ) {
        let speaker_color = target
            .serv_name()
            .and_then(|serv| self.speaker_color(serv, sender, None, true));
        self.add_conversation(
            sender,
            msg,
            ts,
            target,
            highlight,
            is_action,
            None,
            None,
            speaker_color,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_conversation(
        &self,
        sender: &str,
        msg: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        is_action: bool,
        msgid: Option<&str>,
        sender_label: Option<&str>,
        speaker_color: Option<u8>,
    ) {
        let channel_label = match target {
            MsgTarget::Chan { serv, chan } => Some(self.display_channel(serv, chan)),
            _ => None,
        };
        self.ui.add_privmsg_with_channel_label(
            sender,
            msg,
            ts,
            target,
            highlight,
            is_action,
            channel_label.as_deref(),
            msgid,
            sender_label,
            speaker_color,
        );
        if let Some(logger) = self.conversation_logger(target) {
            logger.add_privmsg(sender, msg, ts, target, highlight, is_action);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_multiline_privmsg(
        &self,
        sender: &str,
        lines: &[String],
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        msgid: Option<&str>,
        sender_label: Option<&str>,
        speaker_color: Option<u8>,
    ) {
        let channel_label = match target {
            MsgTarget::Chan { serv, chan } => Some(self.display_channel(serv, chan)),
            _ => None,
        };
        self.ui.add_multiline_privmsg_with_channel_label(
            sender,
            lines,
            ts,
            target,
            highlight,
            channel_label.as_deref(),
            msgid,
            sender_label,
            speaker_color,
        );
        if let Some(logger) = self.conversation_logger(target) {
            for line in lines {
                logger.add_privmsg(sender, line, ts, target, highlight, false);
            }
        }
    }
    fn conversation_logger(&self, target: &MsgTarget) -> Option<&Logger> {
        if matches!(target, MsgTarget::Chan { serv, chan } if self.is_terrain(serv, chan)) {
            return None;
        }
        self.logger.as_ref()
    }

    pub(crate) fn append_message_line(
        &self,
        target: &MsgTarget,
        id: &str,
        text: &str,
        sender: &str,
        ts: OffsetDateTime,
    ) -> bool {
        let appended = self.ui.append_message_line(target, id, text);
        if appended && let Some(logger) = self.conversation_logger(target) {
            logger.add_privmsg(sender, text, ts, target, false, false);
        }
        appended
    }

    delegate!(add_nick(nick: &str, ts: Option<OffsetDateTime>, target: &MsgTarget,));
    delegate!(remove_nick(nick: &str, ts: Option<OffsetDateTime>, target: &MsgTarget,));
    delegate!(rename_nick(
        old_nick: &str,
        new_nick: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
    ));
    delegate!(set_topic(
        topic: &str,
        ts: OffsetDateTime,
        serv: &str,
        chan: &ChanNameRef,
    ));

    pub(crate) fn draw(&self) {
        self.camp_arrival.observe(self);
        self.ui.draw();
    }
    delegate_ui!(add_err_msg(msg: &str, ts: OffsetDateTime, target: &MsgTarget,));
    delegate_ui!(add_client_err_msg(msg: &str, target: &MsgTarget,));
    delegate_ui!(add_client_notify_msg(msg: &str, target: &MsgTarget,));
    delegate_ui!(show_command_feedback(lines: &[String], target: &MsgTarget,));
    delegate_ui!(clear_nicks(serv: &str,));
    delegate_ui!(set_tab_style(style: TabStyle, target: &MsgTarget,));
    delegate_ui!(chan_tab_exists(serv: &str, chan: &ChanNameRef,) -> bool);
    delegate_ui!(user_tab_exists(serv_name: &str, nick: &str,) -> bool);
    delegate_ui!(get_tab_config(serv_name: &str, chan_name: Option<&ChanNameRef>,) -> TabConfig);
    delegate_ui!(set_tab_config(
        serv_name: &str,
        chan_name: Option<&ChanNameRef>,
        config: TabConfig,
    ));

    pub(crate) fn focus_revision(&self) -> Option<u64> {
        self.ui.focus_revision()
    }

    pub(crate) fn current_tab(&self) -> Option<MsgSource> {
        self.ui.current_tab()
    }

    fn uses_session(&self, serv: &str) -> bool {
        self.managed_server
            .as_deref()
            .is_none_or(|managed| managed == serv)
    }

    pub(crate) fn display_channel(&self, serv: &str, channel: &ChanNameRef) -> String {
        if self.uses_session(serv) {
            self.sledteam_session.display_channel(channel)
        } else {
            channel.display().to_owned()
        }
    }

    pub(crate) fn set_sledteam_channel_label(&self, serv: &str, ulid: &str, label: String) {
        if self.uses_session(serv) {
            self.sledteam_session
                .set_channel_label(libtiny_common::ChanName::new(format!("#{ulid}")), label);
        }
    }

    pub(crate) fn record_sledserv_request(
        &self,
        origin: MsgSource,
        command: &str,
        request_id: &str,
    ) -> bool {
        if command.trim_start_matches('/').split_whitespace().next() != Some("hike") {
            return self.sledserv_requests.record(origin, command, request_id);
        }
        if !self
            .sledserv_requests
            .record_hike(origin, command, request_id, self.focus_revision())
        {
            return false;
        }
        let deadline = tokio::time::Instant::now() + hike::REQUEST_TIMEOUT;
        let ui = self.clone();
        let request_id = request_id.to_owned();
        tokio::task::spawn_local(async move {
            if ui.deadline(deadline).await
                && let Some(origin) = ui.sledserv_requests.expire_hike(&request_id)
            {
                hike::report_unconfirmed(&ui, &origin);
                ui.draw();
            }
        });
        true
    }

    pub(crate) fn record_sledserv_join(
        &self,
        origin: MsgSource,
        command: &str,
        request_id: &str,
    ) -> bool {
        self.sledserv_requests
            .record_join(origin, command, request_id)
    }

    pub(crate) fn is_sledserv_request_echo(&self, serv: &str, msg: &str) -> bool {
        self.sledserv_requests.matches_echo(serv, msg)
    }

    pub(crate) fn clear_sledserv_requests(&self, serv: &str) {
        catalogue::invalidate_server(self, serv);
        self.abandon_sledserv_requests(serv, false);
        self.ui
            .terrain_browser_disconnected(serv, "Vocal is disconnected.");
    }

    pub(crate) fn clear_sledserv_hikes(&self, serv: &str) {
        catalogue::invalidate_server(self, serv);
        self.abandon_sledserv_requests(serv, true);
    }

    fn abandon_sledserv_requests(&self, serv: &str, hikes_only: bool) {
        for origin in self.sledserv_requests.clear_server(serv, hikes_only) {
            hike::report_unconfirmed(self, &origin);
        }
    }

    pub(crate) fn consume_sledserv_reply(
        &self,
        serv: &str,
        sender: &str,
        msg: &str,
    ) -> Option<SledservReply> {
        let Some(response) = self.sledserv_requests.consume(serv, sender, msg) else {
            return (sender.eq_ignore_ascii_case(crate::sledserv::NICK)
                && crate::sledserv::is_internal_response(msg))
            .then_some(SledservReply::Displayed);
        };
        if let Some(reply) = response.hike {
            return Some(hike::present(self, &response.origin, reply));
        }
        if let Some((request, result)) = response.browser {
            terrain_browser::apply(self, request, result);
            return Some(SledservReply::Displayed);
        }
        if let Some(entries) = response.catalogue {
            if let Some(entries) = entries {
                catalogue::store(self, response.origin, entries);
            } else if let MsgSource::Chan { serv, chan } = response.origin {
                catalogue::invalidate_channel(self, &serv, &chan);
            }
            return Some(SledservReply::Displayed);
        }
        let join_ulid = response.join_ulid;
        let join_label = response.join_label;
        let target = response.origin.to_target();
        if response.is_feedback {
            self.show_command_feedback(&response.lines, &target);
        } else {
            for line in response.lines {
                self.add_client_msg(&line, &target);
            }
        }
        Some(match join_ulid {
            Some(ulid) => SledservReply::Join {
                ulid,
                label: join_label.expect("join resolution label accompanies ULID"),
            },
            None => SledservReply::Displayed,
        })
    }

    pub(crate) fn mark_intentional_shutdown(&self, serv: &str) {
        self.intentional_shutdowns
            .borrow_mut()
            .insert(serv.to_owned());
    }

    pub(crate) fn take_intentional_shutdown(&self, serv: &str) -> bool {
        self.intentional_shutdowns.borrow_mut().remove(serv)
    }

    #[cfg(test)]
    pub(crate) fn intentional_shutdown_pending(&self, serv: &str) -> bool {
        self.intentional_shutdowns.borrow().contains(serv)
    }

    // Presentation expiry tasks must not keep the LocalSet alive after quit.
    pub(crate) fn deadline(
        &self,
        deadline: tokio::time::Instant,
    ) -> impl Future<Output = bool> + use<> {
        let mut closing = self.closing.subscribe();
        async move {
            tokio::select! {
                biased;
                _ = closing.wait_for(|closing| *closing) => false,
                _ = tokio::time::sleep_until(deadline) => true,
            }
        }
    }

    pub(crate) fn quit(&self, msg: Option<String>) {
        self.camp_arrival.cancel();
        self.ui.quit(msg);
    }

    pub(crate) fn clear_terminal_on_exit(&self) {
        self.ui.clear_terminal_on_exit();
    }

    #[cfg(test)]
    pub(crate) fn pending_sledserv_origins(&self) -> Vec<MsgSource> {
        self.sledserv_requests.origins()
    }
}

pub(crate) async fn task(
    defaults: config::Defaults,
    ui: UI,
    mut clients: Vec<Client>,
    rcv_ev: mpsc::Receiver<libtiny_common::Event>,
) {
    let mut rcv_ev = ReceiverStream::new(rcv_ev);
    while let Some(ev) = rcv_ev.next().await {
        handle_input_ev(&defaults, &ui, &mut clients, ev);
        ui.draw();
    }
}

fn handle_input_ev(
    defaults: &config::Defaults,
    ui: &UI,
    clients: &mut Vec<Client>,
    ev: libtiny_common::Event,
) {
    use libtiny_common::Event::*;
    match ev {
        CommandCompletion { source } => {
            if let Some(client) = clients
                .iter()
                .find(|client| client.get_serv_name() == source.serv_name())
            {
                catalogue::request(ui, client, &source);
            }
        }
        Terrain { invocation, action } => {
            terrain_browser::act(ui, clients, invocation, action);
        }
        OlderHistory { source } => crate::history::request_older(ui, clients, &source),
        Quit { msg } => {
            ui.closing.send_replace(true);
            ui.camp_arrival.cancel();
            for client in clients {
                client.quit(msg.clone());
            }
        }

        Msg { msg, source } => {
            send_msg(ui, clients, &source, msg, false);
        }

        Lines { lines, source } => {
            send_lines(ui, clients, &source, lines);
        }

        Cmd { cmd, source } => {
            run_cmd(&cmd, source, defaults, ui, clients);
        }
    }
}

#[path = "submission.rs"]
mod submission;
use submission::send_lines;
pub(crate) use submission::send_msg;

#[cfg(test)]
mod tests {
    use super::*;
    use libtiny_tui::TUI;
    use tokio::runtime::Builder;
    use tokio_stream::wrappers::ReceiverStream;

    #[test]
    fn clean_quit_signal_stops_ui_task() {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let local = tokio::task::LocalSet::new();

        local.block_on(&runtime, async {
            let (_snd_input, rcv_input) = mpsc::channel(1);
            let (tui, _tui_events) = TUI::run_test(40, 5, ReceiverStream::new(rcv_input).map(Ok));
            let ui = UI::new(tui, None, SledteamSession::default());
            let defaults = config::Defaults {
                nicks: vec!["tiny-test".to_owned()],
                realname: "Tiny test".to_owned(),
                join: Vec::new(),
                tls: false,
            };

            let ui_task =
                tokio::task::spawn_local(task(defaults, ui.clone(), Vec::new(), _tui_events));
            ui.quit(None);

            tokio::time::timeout(std::time::Duration::from_secs(1), ui_task)
                .await
                .expect("UI task did not exit after the clean quit signal")
                .unwrap();
        });
    }
}
pub(crate) enum SledservReply {
    Displayed,
    Join { ulid: String, label: String },
    HikeJoin(hike::Join),
}

#[cfg(test)]
#[path = "submission_tests.rs"]
mod submission_tests;
