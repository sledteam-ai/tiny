#![allow(clippy::unneeded_field_pattern)]
#![allow(clippy::cognitive_complexity)]

mod connection;
mod history;
pub use history::HistoryPage;
mod multiline;
mod outbound;
pub use outbound::MultilineError;
mod pinger;
mod state;
mod stream;
mod utils;

use libtiny_common::{ChanName, ChanNameRef};
pub use libtiny_wire as wire;

use state::State;
use stream::StreamError;

use std::net::SocketAddr;

use tokio::sync::mpsc;

#[macro_use]
extern crate log;

//
// Public API
//

/// `Client` tries to reconnect on error after this many seconds.
pub const RECONNECT_SECS: u64 = 30;

#[derive(Debug, Clone)]
pub struct ServerInfo {
    /// Server address
    pub addr: String,

    /// Server port
    pub port: u16,

    /// Use TLS?
    pub tls: bool,

    /// Server password.
    pub pass: Option<String>,

    /// The username parameter of the USER command sent to the server at the beginning of the connection.
    /// When not provided, the first nick in nicks is used as the username.
    pub user: Option<String>,

    pub realname: String,

    /// Nicks to select when logging in.
    pub nicks: Vec<String>,

    /// Channels to automatically join
    pub auto_join: Vec<ChanName>,

    /// Nickserv password. Sent to NickServ on connecting to the server and nick change, before
    /// join commands.
    pub nickserv_ident: Option<String>,

    /// SASL authentication credentials,
    pub sasl_auth: Option<SASLAuth>,
}

/// SASL authentication mechanisms
/// - <https://ircv3.net/docs/sasl-mechs>
/// - <https://www.alphachat.net/sasl.xhtml>
#[derive(Debug, Clone)]
pub enum SASLAuth {
    Plain {
        username: String,
        password: String,
    },
    External {
        /// PEM-encoded X509 private cert and private key file
        pem: Vec<u8>,
    },
}

/// IRC client events. Returned by `Client` to the users via a channel.
///
/// Note that Client only returns when it can't resolve the domain name. In all other cases (no
/// matter what the error is) it continues, in case of a connection error either by trying another
/// IP address of the same domain, or by waiting `RECONNECT_SECS` seconds and then trying again.
/// The latter happens after sending a `Disconnected` event.
#[derive(Debug)]
pub enum Event {
    /// Client resolving domain name
    ResolvingHost,
    /// Domain name resolved, client trying to connect to the given IP address
    Connecting(SocketAddr),
    /// TCP connection established *and* the introduction sequence with the IRC server started.
    Connected,
    /// Initial or reconnect JOINs queued at the end of registration.
    AutoJoining(Vec<ChanName>),
    /// Disconnected from the server. Usually sent right after an `Event::IoErr`. Client tries to
    /// reconnect after `RECONNECT_SECS` seconds after sending this event.
    Disconnected,
    /// An IO error happened.
    IoErr(std::io::Error),
    /// A TLS error happened
    TlsErr(stream::TlsError),
    /// Remote end closed the connection
    ConnectionClosed,
    /// Client couldn't resolve host address. The client stops after sending this event.
    CantResolveAddr,
    /// Required registration could not complete. Only an explicit reconnect retries.
    RegistrationFailed(String),
    /// Nick changed.
    NickChange {
        new_nick: String,
    },
    /// A message from the server
    Msg(wire::Msg),
    /// One logical IRCv3 `draft/multiline` message reconstructed from a completed batch.
    MultilineMsg(wire::Msg),
    History(HistoryPage),
    HistoryFailed {
        channel: ChanName,
        request: u64,
    },
    /// A wire-protocol error
    WireError(String),
    /// Channel join error message
    ChannelJoinError {
        chan: ChanName,
        msg: String,
    },
}

impl From<StreamError> for Event {
    fn from(err: StreamError) -> Event {
        match err {
            StreamError::TlsError(tls_err) => Event::TlsErr(tls_err),
            StreamError::IoError(io_err) => Event::IoErr(io_err),
        }
    }
}

/// IRC client.
#[derive(Clone)]
pub struct Client {
    /// Channel to the send commands to the main loop. Usually just for sending messages to the
    /// server.
    msg_chan: mpsc::Sender<Cmd>,

    // TODO: This is mostly here to make switching from the old `conn.rs` easier; it may be
    // possible to remove this and maybe have a unique usize in each client as id.
    serv_name: String,

    /// Reference to the state, to be able to provide methods like `get_nick` and
    /// `is_nick_accepted`.
    state: State,
}

impl Client {
    /// Create a new client. Spawns two `tokio` tasks on the given `runtime`. If not given, tasks
    /// are created on the default executor using `tokio::spawn`.
    pub fn new(server_info: ServerInfo) -> (Client, mpsc::Receiver<Event>) {
        connection::connect(server_info, None)
    }

    /// Require capabilities during registration and generate a new nickname for
    /// each connection and each pre-registration nickname collision.
    pub fn new_with_registration(
        server_info: ServerInfo,
        nickname: fn() -> String,
        required_capabilities: &'static [&'static str],
    ) -> (Client, mpsc::Receiver<Event>) {
        connection::connect(
            server_info,
            Some(state::Registration {
                nickname,
                required_capabilities,
            }),
        )
    }

    pub fn request_history(
        &self,
        channel: &ChanNameRef,
        request: u64,
        before: Option<&str>,
    ) -> bool {
        self.state.history_ready()
            && self
                .msg_chan
                .try_send(Cmd::History(
                    channel.to_owned(),
                    request,
                    before.map(str::to_owned),
                ))
                .is_ok()
    }

    /// Reconnect to the server, possibly using a new port.
    pub fn reconnect(&mut self, port: Option<u16>) {
        debug!("reconnect cmd received, port: {port:?}");
        self.msg_chan.try_send(Cmd::Reconnect(port)).unwrap()
    }

    /// Get host name of this connection.
    pub fn get_serv_name(&self) -> &str {
        &self.serv_name
    }

    /// Get current nick. Not that this returns the nick we're currently trying when the nick is
    /// not yet accepted. See `is_nick_accepted`.
    // FIXME: This allocates a String
    pub fn get_nick(&self) -> String {
        self.state.get_nick()
    }

    /// Is current nick accepted by the server?
    pub fn is_nick_accepted(&self) -> bool {
        self.state.is_nick_accepted()
    }

    pub fn receives_multiline(&self) -> bool {
        self.state.multiline_limits().is_some()
    }

    /// Send a message directly to the server. "\r\n" suffix is added by this method.
    pub fn raw_msg(&mut self, msg: &str) {
        self.msg_chan
            .try_send(Cmd::Msg(format!("{msg}\r\n")))
            .unwrap();
    }

    /// Split a privmsg to multiple messages so that each message is, when the hostname and nick
    /// prefix added by the server, fits in one IRC message.
    ///
    /// `extra_len`: Size (in bytes) for a prefix/suffix etc. that'll be added to each line.
    pub fn split_privmsg<'a>(
        &self,
        extra_len: usize,
        msg: &'a str,
    ) -> impl Iterator<Item = &'a str> + 'a {
        // Max msg len calculation adapted from hexchat
        // (src/common/outbound.c:split_up_text)
        let mut max = 512; // RFC 2812
        max -= 3; // :, !, @
        max -= 13; // " PRIVMSG ", " ", :, \r, \n
        max -= self.get_nick().len();
        max -= extra_len;
        match self.state.get_usermask() {
            None => {
                max -= 9; // max username
                max -= 64; // max possible hostname (63) + '@'
                // NOTE(osa): I think hexchat has an error here, it
                // uses 65
            }
            Some(ref usermask) => {
                max -= usermask.len();
            }
        }

        assert!(max > 0);

        utils::split_iterator(msg, max)
    }

    /// Send a privmsg. Note that this method does not split long messages into smaller messages;
    /// use `split_privmsg` for that.
    pub fn privmsg(&mut self, target: &str, msg: &str, is_action: bool) {
        let wire_fn = if is_action {
            wire::action
        } else {
            wire::privmsg
        };
        self.msg_chan
            .try_send(Cmd::Msg(wire_fn(target, msg)))
            .unwrap();
    }

    /// Join the given list of channels.
    pub fn join<'a, I>(&mut self, chans: I)
    where
        I: Iterator<Item = &'a ChanNameRef> + 'a,
    {
        assert!(self.try_join(chans), "unable to queue IRC JOIN");
    }

    /// Queue a native JOIN and report whether the connection accepted it for sending.
    pub fn try_join<'a, I>(&self, chans: I) -> bool
    where
        I: Iterator<Item = &'a ChanNameRef> + 'a,
    {
        self.msg_chan.try_send(Cmd::Msg(wire::join(chans))).is_ok()
    }

    /// Leave a channel.
    pub fn part(&mut self, chan: &ChanNameRef, reason: Option<String>) {
        self.try_part(chan, reason);
    }

    /// Queue PART for a joined channel. Confirmation still comes from IRC.
    pub fn try_part(&mut self, chan: &ChanNameRef, reason: Option<String>) -> bool {
        self.state.leave_channel(&mut self.msg_chan, chan, reason)
    }

    /// Set away status. `None` means not away.
    pub fn away(&mut self, msg: Option<&str>) {
        self.state.set_away(msg);
        self.msg_chan.try_send(Cmd::Msg(wire::away(msg))).unwrap()
    }

    /// Change nick. This may fail (ERR_NICKNAMEINUSE) so wait for confirmation (a NICK message
    /// back from the server, with the old nick as prefix).
    pub fn nick(&mut self, new_nick: &str) {
        self.msg_chan
            .try_send(Cmd::Msg(wire::nick(new_nick)))
            .unwrap()
    }

    /// Send a QUIT message to the server, with optional "reason". This stops the client; so the
    /// sender end of the `Cmd` channel and the receiver end of the IRC message channel (for
    /// outgoing messages) will be dropped.
    pub fn quit(&mut self, reason: Option<String>) {
        debug!("quit cmd received");
        // Kill any retry join tasks to prevent quit delay
        self.state.kill_join_tasks();
        if let Err(tokio::sync::mpsc::error::TrySendError::Full(command)) =
            self.msg_chan.try_send(Cmd::Quit(reason))
        {
            let sender = self.msg_chan.clone();
            tokio::task::spawn_local(async move {
                let _ = sender.send(command).await;
            });
        }
    }

    /// Get all nicks in a channel.
    pub fn get_chan_nicks(&self, chan: &ChanNameRef) -> Vec<String> {
        self.state.get_chan_nicks(chan)
    }
}

//
// End of public API
//

#[derive(Debug)]
enum Cmd {
    /// Send this IRC message to the server. Note that this needs to be a valid IRC message
    /// (including the trailing "\r\n").
    Msg(String),
    History(libtiny_common::ChanName, u64, Option<String>),
    /// Reconnect to the server, possibly using a new port.
    Reconnect(Option<u16>),
    /// Close the connection. This sends a QUIT message to the server (with optional "reason") and
    /// then all tasks return.
    Quit(Option<String>),
}

#[cfg(test)]
mod client_send_tests {
    use super::*;

    fn server_info() -> ServerInfo {
        ServerInfo {
            addr: "irc.example".to_owned(),
            port: 6667,
            tls: false,
            pass: None,
            user: None,
            realname: "Tiny User".to_owned(),
            nicks: vec!["tiny".to_owned()],
            auto_join: Vec::new(),
            nickserv_ident: None,
            sasl_auth: None,
        }
    }

    fn test_client() -> (Client, mpsc::Receiver<Cmd>) {
        let (msg_chan, rcv_cmd) = mpsc::channel(10);
        (
            Client {
                msg_chan,
                serv_name: "irc.example".to_owned(),
                state: State::new(server_info()),
            },
            rcv_cmd,
        )
    }

    fn negotiate_multiline(client: &Client) {
        let (mut snd_ev, _rcv_ev) = mpsc::channel(10);
        let (mut snd_wire, mut rcv_wire) = mpsc::channel(10);
        let mut ls = wire::Msg {
            tags: Vec::new(),
            pfx: None,
            cmd: wire::Cmd::CAP {
                client: "*".to_owned(),
                subcommand: "LS".to_owned(),
                continuation: false,
                params: vec![
                    "batch".to_owned(),
                    "draft/multiline=max-bytes=16384,max-lines=64".to_owned(),
                ],
            },
        };
        client.state.update(&mut ls, &mut snd_ev, &mut snd_wire);
        while rcv_wire.try_recv().is_ok() {}

        let mut ack = wire::Msg {
            tags: Vec::new(),
            pfx: None,
            cmd: wire::Cmd::CAP {
                client: "*".to_owned(),
                subcommand: "ACK".to_owned(),
                continuation: false,
                params: vec!["batch".to_owned(), "draft/multiline".to_owned()],
            },
        };
        client.state.update(&mut ack, &mut snd_ev, &mut snd_wire);
    }

    #[test]
    fn client_emits_exact_multiline_batches_with_unique_references() {
        let (mut client, mut rcv_cmd) = test_client();
        negotiate_multiline(&client);

        let lines = vec!["first".to_owned(), "second".to_owned()];
        assert!(client.multiline_privmsg("#tiny", &lines));
        assert!(client.multiline_privmsg("#tiny", &lines));

        let first = rcv_cmd.try_recv().unwrap();
        let second = rcv_cmd.try_recv().unwrap();
        assert!(matches!(
            first,
            Cmd::Msg(ref wire) if wire == concat!(
                "BATCH +tiny1 draft/multiline #tiny\r\n",
                "@batch=tiny1 PRIVMSG #tiny :first\r\n",
                "@batch=tiny1 PRIVMSG #tiny :second\r\n",
                "BATCH -tiny1\r\n",
            )
        ));
        assert!(matches!(
            second,
            Cmd::Msg(ref wire) if wire.starts_with("BATCH +tiny2 draft/multiline #tiny\r\n")
                && wire.ends_with("BATCH -tiny2\r\n")
        ));
    }

    #[test]
    fn unsupported_multiline_falls_back_and_single_line_path_is_unchanged() {
        let (mut client, mut rcv_cmd) = test_client();
        let lines = vec!["first".to_owned(), "second".to_owned()];
        assert!(!client.multiline_privmsg("#tiny", &lines));
        assert!(rcv_cmd.try_recv().is_err());

        client.privmsg("#tiny", "ordinary", false);
        assert!(matches!(
            rcv_cmd.try_recv().unwrap(),
            Cmd::Msg(ref wire) if wire == "PRIVMSG #tiny :ordinary\r\n"
        ));
    }
}
