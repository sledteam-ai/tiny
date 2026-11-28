//! UI event handling

use crate::cmd::run_cmd;
use crate::config;
use crate::sledserv::PendingRequests;
use crate::sledteam_session::SledteamSession;
use libtiny_client::Client;
use libtiny_common::{ChanNameRef, MsgSource, MsgTarget, TabStyle};
use libtiny_logger::Logger;
use libtiny_tui::TUI;

use libtiny_tui::config::TabConfig;
use time::Tm;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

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
    sledserv_requests: PendingRequests,
    pub(crate) camp_arrival: crate::camp_arrival::Arrival,
    pub(crate) joins: crate::joins::JoinIntents,
    intentional_shutdowns: Rc<RefCell<HashSet<String>>>,
    sledteam_session: SledteamSession,
    managed_server: Option<String>,
}

impl UI {
    pub(crate) fn new(ui: TUI, logger: Option<Logger>, sledteam_session: SledteamSession) -> UI {
        UI {
            ui,
            logger,
            sledserv_requests: PendingRequests::default(),
            camp_arrival: crate::camp_arrival::Arrival::default(),
            joins: crate::joins::JoinIntents::default(),
            intentional_shutdowns: Rc::new(RefCell::new(HashSet::new())),
            sledteam_session,
            managed_server: None,
        }
    }

    pub(crate) fn bind_managed_server(&mut self, serv: &str) {
        self.managed_server = Some(serv.to_owned());
        self.ui
            .set_participant_labels(serv, self.sledteam_session.participants());
    }

    pub(crate) fn is_managed_server(&self, serv: &str) -> bool {
        self.managed_server.as_deref() == Some(serv)
    }

    pub(crate) fn participant_name<'a>(&'a self, serv: &str, nick: &'a str) -> &'a str {
        if self.is_managed_server(serv)
            && let Some((_, label)) = self
                .sledteam_session
                .participants()
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(nick))
        {
            return label;
        }
        nick
    }

    pub(crate) fn resolve_participant(
        &self,
        serv: &str,
        name: &str,
    ) -> Result<Option<&str>, String> {
        if self.is_managed_server(serv) {
            self.sledteam_session.resolve_participant(name)
        } else {
            Ok(None)
        }
    }

    pub(crate) fn take_initial_camp_hint(&self, serv: &str, channel: &ChanNameRef) -> bool {
        self.uses_session(serv) && self.sledteam_session.take_initial_camp_hint(channel)
    }

    pub(crate) fn new_server_tab(&self, serv_name: &str, alias: Option<String>) {
        self.ui.new_server_tab(serv_name, alias);
        if let Some(logger) = &self.logger {
            logger.new_server_tab(serv_name);
        }
    }

    delegate!(close_server_tab(serv: &str,));
    pub(crate) fn new_chan_tab(&self, serv: &str, chan: &ChanNameRef) {
        self.ui
            .new_chan_tab_with_alias(serv, chan, Some(self.display_channel(serv, chan)));
        if let Some(logger) = &self.logger {
            logger.new_chan_tab(serv, chan);
        }
    }
    delegate_ui!(focus_chan_tab(serv: &str, chan: &ChanNameRef,));
    delegate!(close_chan_tab(serv: &str, chan: &ChanNameRef,));
    delegate!(close_user_tab(serv: &str, nick: &str,));
    delegate!(add_client_msg(msg: &str, target: &MsgTarget,));
    delegate!(add_msg(msg: &str, ts: Tm, target: &MsgTarget,));
    pub(crate) fn add_privmsg(
        &self,
        sender: &str,
        msg: &str,
        ts: Tm,
        target: &MsgTarget,
        highlight: bool,
        is_action: bool,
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
        );
        if let Some(logger) = &self.logger {
            logger.add_privmsg(sender, msg, ts, target, highlight, is_action);
        }
    }

    pub(crate) fn add_multiline_privmsg(
        &self,
        sender: &str,
        lines: &[String],
        ts: Tm,
        target: &MsgTarget,
        highlight: bool,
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
        );
        if let Some(logger) = &self.logger {
            for line in lines {
                logger.add_privmsg(sender, line, ts, target, highlight, false);
            }
        }
    }
    delegate!(add_nick(nick: &str, ts: Option<Tm>, target: &MsgTarget,));
    delegate!(remove_nick(nick: &str, ts: Option<Tm>, target: &MsgTarget,));
    delegate!(rename_nick(
        old_nick: &str,
        new_nick: &str,
        ts: Tm,
        target: &MsgTarget,
    ));
    delegate!(set_topic(
        topic: &str,
        ts: Tm,
        serv: &str,
        chan: &ChanNameRef,
    ));

    pub(crate) fn draw(&self) {
        self.camp_arrival.observe(self);
        self.ui.draw();
    }
    delegate_ui!(add_err_msg(msg: &str, ts: Tm, target: &MsgTarget,));
    delegate_ui!(add_client_err_msg(msg: &str, target: &MsgTarget,));
    delegate_ui!(show_command_feedback(lines: &[String], target: &MsgTarget,));
    delegate_ui!(clear_nicks(serv: &str,));
    delegate_ui!(set_nick(serv: &str, nick: &str,));
    delegate_ui!(set_tab_style(style: TabStyle, target: &MsgTarget,));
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
        self.sledserv_requests.record(origin, command, request_id)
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

    pub(crate) fn clear_sledserv_requests(&self, serv: &str) {
        self.sledserv_requests.clear_server(serv);
    }

    pub(crate) fn consume_sledserv_reply(
        &self,
        serv: &str,
        sender: &str,
        msg: &str,
    ) -> Option<SledservReply> {
        let Some(response) = self.sledserv_requests.consume(serv, sender, msg) else {
            return (sender.eq_ignore_ascii_case(crate::sledserv::NICK)
                && crate::sledserv::is_span_creation_response(msg))
            .then_some(SledservReply::Displayed);
        };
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
            Some(ulid) if response.background_join => SledservReply::BackgroundJoin {
                ulid,
                label: join_label.expect("created Span label accompanies ULID"),
            },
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
        Quit { msg } => {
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

fn send_lines(ui: &UI, clients: &mut [Client], src: &MsgSource, lines: Vec<String>) {
    send_composition(ui, clients, src, lines, false, true);
}

pub(crate) fn send_msg(
    ui: &UI,
    clients: &mut [Client],
    src: &MsgSource,
    msg: String,
    is_action: bool,
) {
    send_composition(ui, clients, src, vec![msg], is_action, false);
}

fn send_composition(
    ui: &UI,
    clients: &mut [Client],
    src: &MsgSource,
    lines: Vec<String>,
    is_action: bool,
    from_composer: bool,
) {
    if lines.is_empty() {
        return;
    }
    if src.serv_name() == "mentions" {
        if clients.is_empty() {
            ui.add_client_err_msg(
                "No connected server found, please use `/connect <server>` to connect to a server",
                &MsgTarget::CurrentTab,
            );
        } else {
            ui.add_client_err_msg(
                "You are on the mentions tab, please use `/switch <tab name>` to switch to a tab",
                &MsgTarget::CurrentTab,
            );
        }
        return;
    }

    // We only remove a client when its server tab is closed (which also closes its channel tabs),
    // so if a tab exists its client must also be available.
    let client = clients
        .iter_mut()
        .find(|client| client.get_serv_name() == src.serv_name())
        .unwrap();

    // `ui_target`: Where to show the message on ui.
    // `msg_target`: Actual PRIVMSG target to send to the server.
    let (ui_target, msg_target): (MsgTarget, &str) = {
        match src {
            MsgSource::Serv { .. } => {
                // We don't split raw messages to 512-bytes long chunks.
                for line in &lines {
                    if ui.is_managed_server(src.serv_name()) && raw_nick_command(line) {
                        ui.add_client_err_msg(
                            "The managed Sledteam nickname is fixed",
                            &MsgTarget::CurrentTab,
                        );
                    } else {
                        client.raw_msg(line);
                    }
                }
                return;
            }

            MsgSource::Chan { serv, chan } => (MsgTarget::Chan { serv, chan }, chan.display()),

            MsgSource::User { serv, nick } => {
                let msg_target = if nick.eq_ignore_ascii_case("nickserv")
                    || nick.eq_ignore_ascii_case("chanserv")
                {
                    MsgTarget::Server { serv }
                } else {
                    MsgTarget::User { serv, nick }
                };
                (msg_target, nick)
            }
        }
    };

    let mut addressed_lines = None;
    if matches!(src, MsgSource::Chan { .. })
        && !is_action
        && let Some((name, message)) = lines[0].trim_start().split_once(':')
    {
        match ui.resolve_participant(src.serv_name(), name) {
            Ok(Some(nick)) if name != nick => {
                let mut replacement = lines.clone();
                let indent = lines[0].len() - lines[0].trim_start().len();
                replacement[0] = format!("{}{nick}:{message}", &lines[0][..indent]);
                addressed_lines = Some(replacement);
            }
            Ok(_) => {}
            Err(error) => {
                ui.add_client_err_msg(&error, &ui_target);
                if from_composer {
                    ui.ui.restore_composition(&lines, &ui_target);
                }
                return;
            }
        }
    }
    let wire_lines = addressed_lines.as_deref().unwrap_or(&lines);

    let needs_batch = !is_action
        && (lines.len() > 1
            || client
                .split_privmsg(msg_target.len(), &wire_lines[0])
                .next()
                != Some(wire_lines[0].as_str()));
    if needs_batch {
        match client.try_multiline_privmsg(msg_target, wire_lines) {
            Ok(()) => {
                ui.add_multiline_privmsg(
                    &client.get_nick(),
                    &lines,
                    time::now(),
                    &ui_target,
                    false,
                );
                return;
            }
            Err(error) => {
                if ui.uses_session(src.serv_name())
                    && let Some(reason) = ui.sledteam_session.utterance_rejection(src, error)
                {
                    ui.add_client_err_msg(&reason, &ui_target);
                    ui.ui.restore_composition(&lines, &ui_target);
                    return;
                }
            }
        }
    }

    let ts = time::now();
    let extra_len = msg_target.len() + if is_action { 9 } else { 0 };
    for (line, display) in wire_lines.iter().zip(&lines) {
        // Retain ordinary IRC's historical blank-line and fragmentation fallback.
        let msg = if from_composer && line.is_empty() {
            " "
        } else {
            line
        };
        for fragment in client.split_privmsg(extra_len, msg) {
            client.privmsg(msg_target, fragment, is_action);
            if line == display {
                ui.add_privmsg(
                    &client.get_nick(),
                    fragment,
                    ts,
                    &ui_target,
                    false,
                    is_action,
                );
            }
        }
        if line != display {
            ui.add_privmsg(
                &client.get_nick(),
                display,
                ts,
                &ui_target,
                false,
                is_action,
            );
        }
    }
}

fn raw_nick_command(line: &str) -> bool {
    line.split_ascii_whitespace()
        .find(|part| !part.starts_with(['@', ':']))
        .is_some_and(|command| command.eq_ignore_ascii_case("NICK"))
}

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
    BackgroundJoin { ulid: String, label: String },
}

#[cfg(test)]
#[path = "submission_tests.rs"]
mod submission_tests;
