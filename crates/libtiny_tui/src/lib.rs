#![allow(clippy::too_many_arguments)]
#![allow(clippy::cognitive_complexity)]

mod command_activity;
mod command_completion;
mod composer;
pub mod config;
mod exit_dialogue;
mod focus_history;
mod help_dialog;
mod input_area;
mod key_map;
mod line_split;
mod messaging;
#[doc(hidden)]
pub mod msg_area; // Public to be able to use in an example
mod notifier;
mod tab;
mod termbox;
mod terrain_browser;
pub use terrain_browser::{TerrainInventory, TerrainNode};
pub mod test_utils;
#[doc(hidden)]
pub mod trie; // Public for benchmarks
pub mod tui; // Public for benchmarks
mod utils;
mod widget;

#[cfg(test)]
mod tests;

use crate::tui::{CmdResult, TUIRet};
use config::TabConfig;
use libtiny_common::{ChanNameRef, Event, MsgSource, MsgTarget, TabStyle};
pub use notifier::Notifier;
use term_input::Input;
pub use tui::{HistoryCursor, HistoryEntry, command_infos};

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use time::OffsetDateTime;
use tokio::select;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::mpsc;
use tokio::task::spawn_local;
use tokio_stream::wrappers::{ReceiverStream, SignalStream};
use tokio_stream::{Stream, StreamExt};

#[macro_use]
extern crate log;

#[derive(Clone)]
pub struct TUI {
    inner: Weak<RefCell<tui::TUI>>,
    snd_quit: mpsc::Sender<Option<String>>,
}

impl TUI {
    pub fn run(config_path: PathBuf) -> (TUI, mpsc::Receiver<Event>) {
        // Subscribe before reading the initial PTY size so a startup resize cannot be missed.
        let resize_signal = signal(SignalKind::window_change());
        let tui = Rc::new(RefCell::new(tui::TUI::new(config_path)));
        let inner = Rc::downgrade(&tui);

        let (snd_ev, rcv_ev) = mpsc::channel(10);
        let (snd_quit, rcv_quit) = mpsc::channel(1);

        // For SIGWINCH handler
        let (snd_abort, rcv_abort) = mpsc::channel::<()>(1);

        match resize_signal {
            Ok(signal) => {
                spawn_local(sigwinch_handler(inner.clone(), rcv_abort, signal));
            }
            Err(err) => debug!("Can't install SIGWINCH handler: {err:?}"),
        }

        // Spawn input handler task
        let input = Input::new();
        spawn_local(input_handler(input, tui, snd_ev, snd_abort, rcv_quit));

        (TUI { inner, snd_quit }, rcv_ev)
    }

    /// Create a test instance that doesn't render to the terminal, just updates the termbox
    /// buffer. Useful for testing. See also [`get_front_buffer`](TUI::get_front_buffer).
    pub fn run_test<S>(width: u16, height: u16, input_stream: S) -> (TUI, mpsc::Receiver<Event>)
    where
        S: Stream<Item = std::io::Result<term_input::Event>> + Unpin + 'static,
    {
        let tui = Rc::new(RefCell::new(tui::TUI::new_test(width, height)));
        let inner = Rc::downgrade(&tui);

        let (snd_ev, rcv_ev) = mpsc::channel(10);
        let (snd_quit, rcv_quit) = mpsc::channel(1);

        // We don't need to handle SIGWINCH in testing so the receiver end is not used
        let (snd_abort, _rcv_abort) = mpsc::channel::<()>(1);

        // Spawn input handler task
        spawn_local(input_handler(
            input_stream,
            tui,
            snd_ev,
            snd_abort,
            rcv_quit,
        ));

        (TUI { inner, snd_quit }, rcv_ev)
    }

    /// Follow the same clean shutdown path as the `/quit` command.
    pub fn quit(&self, msg: Option<String>) {
        let _ = self.snd_quit.try_send(msg);
    }

    pub fn clear_terminal_on_exit(&self) {
        if let Some(tui) = self.inner.upgrade() {
            tui.borrow_mut().clear_terminal_on_exit();
        }
    }

    /// Get termbox front buffer. Useful for testing rendering.
    pub fn get_front_buffer(&self) -> termbox_simple::CellBuf {
        self.inner.upgrade().unwrap().borrow().get_front_buffer()
    }
}

async fn sigwinch_handler(
    tui: Weak<RefCell<tui::TUI>>,
    rcv_abort: mpsc::Receiver<()>,
    signal: Signal,
) {
    let mut stream_fused = SignalStream::new(signal).fuse();
    let mut rcv_abort_fused = ReceiverStream::new(rcv_abort).fuse();

    loop {
        select! {
            _ = stream_fused.next() => {
                match tui.upgrade() {
                    None => {
                        return;
                    }
                    Some(tui) => {
                        tui.borrow_mut().resize();
                    }
                }
            },
            _ = rcv_abort_fused.next() => {
                return;
            }
        }
    }
}

async fn input_handler<S>(
    mut input_stream: S,
    tui: Rc<RefCell<tui::TUI>>,
    snd_ev: mpsc::Sender<Event>,
    snd_abort: mpsc::Sender<()>,
    rcv_quit: mpsc::Receiver<Option<String>>,
) where
    S: Stream<Item = std::io::Result<term_input::Event>> + Unpin,
{
    let mut rcv_quit = ReceiverStream::new(rcv_quit);
    loop {
        let input = select! {
            input = input_stream.next() => input,
            msg = rcv_quit.next() => {
                if let Some(msg) = msg {
                    snd_ev.try_send(Event::Quit { msg }).unwrap();
                }
                let _ = snd_abort.try_send(());
                return;
            }
        };
        match input {
            None => {
                break;
            }
            Some(Err(io_err)) => {
                debug!("term_input error: {io_err:?}");
                break;
            }
            Some(Ok(ev)) => {
                let tui_ret = tui.borrow_mut().handle_input_event(ev);
                match tui_ret {
                    Some(TUIRet::KeyCommand { cmd, from }) => {
                        let result = tui.borrow_mut().try_handle_cmd(&cmd, &from);
                        match result {
                            CmdResult::Handled => {}
                            CmdResult::Pass => {
                                snd_ev.try_send(Event::Cmd { cmd, source: from }).unwrap()
                            }
                            CmdResult::Quit(msg) => {
                                snd_ev.try_send(Event::Quit { msg }).unwrap();
                                let _ = snd_abort.try_send(());
                                return;
                            }
                        }
                    }

                    Some(TUIRet::Input { msg, from }) => {
                        if msg[0] == '/' {
                            // Handle TUI commands, send others to downstream
                            let cmd: String = msg[1..].iter().collect();
                            let result = tui.borrow_mut().try_handle_cmd(&cmd, &from);
                            match result {
                                CmdResult::Handled => {}
                                CmdResult::Pass => {
                                    snd_ev.try_send(Event::Cmd { cmd, source: from }).unwrap()
                                }
                                CmdResult::Quit(msg) => {
                                    snd_ev.try_send(Event::Quit { msg }).unwrap();
                                    let _ = snd_abort.try_send(());
                                    return;
                                }
                            }
                        } else {
                            snd_ev
                                .try_send(Event::Msg {
                                    msg: msg.into_iter().collect(),
                                    source: from,
                                })
                                .unwrap();
                        }
                    }

                    Some(TUIRet::Lines { lines, from }) => {
                        snd_ev
                            .try_send(Event::Lines {
                                lines,
                                source: from,
                            })
                            .unwrap();
                    }

                    Some(TUIRet::Terrain { invocation, action }) => {
                        if let Err(error) = snd_ev.try_send(Event::Terrain { invocation, action })
                            && let Event::Terrain { invocation, action } = error.into_inner()
                            && let Some(browser) = &mut tui.borrow_mut().terrain_browser
                            && browser.invocation == invocation
                        {
                            browser.action_send_failed(action);
                        }
                    }
                    Some(TUIRet::CommandCompletion(source)) => {
                        let _ = snd_ev.try_send(Event::CommandCompletion { source });
                    }
                    Some(TUIRet::OlderHistory(source)) => {
                        let _ = snd_ev.try_send(Event::OlderHistory { source });
                    }
                    None => {}
                }
            }
        }

        tui.borrow_mut().draw();
    }
}

macro_rules! delegate {
    ( $name:ident ( $( $x:ident: $t:ty, )* ) ) => {
        pub fn $name(&self, $($x: $t,)*) {
            if let Some(inner) = self.inner.upgrade() {
                inner.borrow_mut().$name( $( $x, )* );
            }
        }
    }
}

impl TUI {
    delegate!(draw());
    delegate!(open_command_help(source: MsgSource,));
    delegate!(set_channel_commands(serv: &str, chan: &ChanNameRef, commands: &[libtiny_common::CommandInfo<String>],));
    delegate!(set_command_completions(commands: &'static [libtiny_common::CommandInfo],));
    delegate!(restore_composition(lines: &[String], target: &MsgTarget,));
    delegate!(show_command_feedback(lines: &[String], target: &MsgTarget,));
    delegate!(new_server_tab(serv_name: &str, alias: Option<String>,));
    delegate!(close_server_tab(serv_name: &str,));
    delegate!(new_chan_tab(serv_name: &str, chan: &ChanNameRef,));
    delegate!(new_chan_tab_with_alias(
        serv_name: &str,
        chan: &ChanNameRef,
        alias: Option<String>,
    ));
    delegate!(focus_chan_tab(serv_name: &str, chan: &ChanNameRef,));
    delegate!(focus_server_tab(serv_name: &str,));
    delegate!(close_chan_tab(serv_name: &str, chan: &ChanNameRef,));
    delegate!(close_user_tab(serv_name: &str, nick: &str,));
    delegate!(add_client_msg(msg: &str, target: &MsgTarget,));
    delegate!(add_client_notify_msg(msg: &str, target: &MsgTarget,));
    delegate!(add_msg(msg: &str, ts: OffsetDateTime, target: &MsgTarget,));
    delegate!(add_err_msg(msg: &str, ts: OffsetDateTime, target: &MsgTarget,));
    delegate!(add_client_err_msg(msg: &str, target: &MsgTarget,));
    delegate!(clear_nicks(serv_name: &str,));
    delegate!(set_participant_labels(serv: &str, labels: &std::collections::BTreeMap<String, String>, musher_colour: u8,));
    delegate!(set_nick(serv_name: &str, new_nick: &str,));
    delegate!(add_privmsg(
        sender: &str,
        msg: &str,
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        is_action: bool,
    ));
    delegate!(add_privmsg_with_channel_label(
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
    ));
    delegate!(add_multiline_privmsg(
        sender: &str,
        lines: &[String],
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
    ));
    delegate!(add_multiline_privmsg_with_channel_label(
        sender: &str,
        lines: &[String],
        ts: OffsetDateTime,
        target: &MsgTarget,
        highlight: bool,
        channel_label: Option<&str>,
        msgid: Option<&str>,
        sender_label: Option<&str>,
        speaker_color: Option<u8>,
    ));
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
        serv_name: &str,
        chan_name: &ChanNameRef,
    ));
    delegate!(set_tab_style(style: TabStyle, target: &MsgTarget,));

    pub fn get_tab_config(&self, serv_name: &str, chan_name: Option<&ChanNameRef>) -> TabConfig {
        self.inner
            .upgrade()
            .map(|tui| tui.borrow().get_tab_config(serv_name, chan_name))
            .unwrap_or_default()
    }

    pub fn set_tab_config(
        &self,
        serv_name: &str,
        chan_name: Option<&ChanNameRef>,
        config: TabConfig,
    ) {
        if let Some(tui) = self.inner.upgrade() {
            tui.borrow_mut()
                .set_tab_config(serv_name, chan_name, config);
        }
    }

    pub fn chan_tab_exists(&self, serv: &str, chan: &ChanNameRef) -> bool {
        self.inner
            .upgrade()
            .is_some_and(|tui| tui.borrow().chan_tab_exists(serv, chan))
    }

    pub fn user_tab_exists(&self, serv_name: &str, nick: &str) -> bool {
        match self.inner.upgrade() {
            Some(tui) => tui.borrow().user_tab_exists(serv_name, nick),
            None => false,
        }
    }

    /// Changes whenever a different tab has been painted, including input-only switches.
    pub fn focus_revision(&self) -> Option<u64> {
        self.inner
            .upgrade()
            .map(|tui| tui.borrow().focus_history.revision())
    }

    pub fn current_tab(&self) -> Option<MsgSource> {
        self.inner
            .upgrade()
            .map(|tui| tui.borrow().current_tab().clone())
    }
}

impl TUI {
    pub fn subscribe_focus(&self) -> Option<mpsc::UnboundedReceiver<MsgSource>> {
        self.inner
            .upgrade()
            .map(|tui| tui.borrow_mut().focus_history.subscribe())
    }

    pub fn request_initial_history(
        &self,
        serv: &str,
        chan: &ChanNameRef,
        send: impl FnOnce(u64) -> bool,
    ) {
        if let Some(tui) = self.inner.upgrade() {
            tui.borrow_mut().request_initial_history(serv, chan, send);
        }
    }

    pub fn request_older_history(
        &self,
        serv: &str,
        chan: &ChanNameRef,
        send: impl FnOnce(u64, Option<&str>) -> bool,
    ) {
        if let Some(tui) = self.inner.upgrade() {
            tui.borrow_mut().request_older_history(serv, chan, send);
        }
    }

    delegate!(history_failed(serv: &str, chan: &ChanNameRef, request: u64,));
    delegate!(cancel_history(serv: &str,));
    delegate!(cancel_channel_history(serv: &str, chan: &ChanNameRef,));
    delegate!(insert_history(
        serv: &str,
        chan: &ChanNameRef,
        request: u64,
        cursor: HistoryCursor,
        entries: Vec<HistoryEntry>,
    ));

    pub fn history_cursor(&self, serv: &str, chan: &ChanNameRef) -> Option<HistoryCursor> {
        self.inner.upgrade()?.borrow().history_cursor(serv, chan)
    }

    pub fn has_channel_message(&self, serv: &str, chan: &ChanNameRef, id: &str) -> bool {
        self.inner
            .upgrade()
            .is_some_and(|tui| tui.borrow().has_channel_message(serv, chan, id))
    }

    pub fn append_message_line(&self, target: &MsgTarget, id: &str, text: &str) -> bool {
        self.inner
            .upgrade()
            .is_some_and(|tui| tui.borrow_mut().append_message_line(target, id, text))
    }
}
