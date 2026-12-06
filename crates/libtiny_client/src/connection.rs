//! Connection lifecycle, reconnects and IRC traffic.

use std::{
    net::{SocketAddr, ToSocketAddrs},
    time::Duration,
};

use futures_util::future::FutureExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    pin, select,
    sync::mpsc,
};
use tokio_stream::{StreamExt, wrappers::ReceiverStream};

use crate::{
    Client, Cmd, Event, RECONNECT_SECS, SASLAuth, ServerInfo, history, multiline,
    pinger::{self, Pinger},
    state::{Registration, State},
    stream::Stream,
    wire,
};

pub(super) fn connect(
    server_info: ServerInfo,
    registration: Option<Registration>,
) -> (Client, mpsc::Receiver<Event>) {
    let serv_name = server_info.addr.clone();

    //
    // Create communication channels
    //

    // Channel for returning IRC events to user.
    let (snd_ev, rcv_ev) = mpsc::channel::<Event>(100);

    // Channel for commands from user.
    let (snd_cmd, rcv_cmd) = mpsc::channel::<Cmd>(100);

    //
    // Create the main loop task
    //

    let irc_state = State::new(server_info.clone());
    irc_state.set_registration(registration);
    let task = main_loop(
        server_info,
        irc_state.clone(),
        snd_ev,
        rcv_cmd,
        registration.is_some(),
    );
    tokio::task::spawn_local(task);

    (
        Client {
            msg_chan: snd_cmd,
            serv_name,
            state: irc_state,
        },
        rcv_ev,
    )
}

async fn main_loop(
    server_info: ServerInfo,
    irc_state: State,
    mut snd_ev: mpsc::Sender<Event>,
    rcv_cmd: mpsc::Receiver<Cmd>,
    required_registration: bool,
) {
    let mut rcv_cmd = ReceiverStream::new(rcv_cmd).fuse();

    // We allow changing ports when reconnecting, so `mut`
    let mut port = server_info.port;

    // Whether to wait before trying to (re)connect
    let mut wait = false;
    let mut registration_failed = false;

    // Main loop just tries to (re)connect
    'connect: loop {
        if required_registration {
            irc_state.mark_disconnected();
        }
        if wait {
            match wait_(&mut rcv_cmd, !registration_failed).await {
                TaskResult::Done(()) => {}
                TaskResult::Reconnect(mb_port) => {
                    port = mb_port.unwrap_or(port);
                    wait = false;
                    registration_failed = false;
                    continue;
                }
                TaskResult::Return => {
                    return;
                }
            }
        }

        // Channel for the sender task. Messages are complete IRC messages (including the
        // trailing "\r\n") and the task directly sends them to the server.
        let (mut snd_msg, rcv_msg) = mpsc::channel::<String>(100);

        //
        // Resolve IP address
        //

        snd_ev.send(Event::ResolvingHost).await.unwrap();

        let serv_name = server_info.addr.clone();

        debug!("Resolving address");

        let serv_name_clone = serv_name.clone();

        let addr_iter = match resolve_addr(serv_name_clone, port, &mut rcv_cmd).await {
            TaskResult::Done(Ok(addr_iter)) => {
                debug!("resolve_addr: done");
                addr_iter
            }
            TaskResult::Done(Err(err)) => {
                debug!("resolve_addr: {err:?}");
                snd_ev.send(Event::IoErr(err)).await.unwrap();
                wait = true;
                continue;
            }
            TaskResult::Reconnect(mb_port) => {
                debug!("resolve_addr: try again");
                port = mb_port.unwrap_or(port);
                wait = false;
                continue;
            }
            TaskResult::Return => {
                debug!("resolve_addr: return");
                return;
            }
        };

        let addrs = addr_iter.collect::<Vec<_>>();

        if addrs.is_empty() {
            snd_ev.send(Event::CantResolveAddr).await.unwrap();
            return;
        }

        debug!("Address resolved: {addrs:?}");

        //
        // Establish TCP connection to the server
        //

        let sasl_pem = if let Some(SASLAuth::External { pem }) = &server_info.sasl_auth {
            Some(pem)
        } else {
            None
        };

        let stream = match try_connect(
            addrs,
            &serv_name,
            server_info.tls,
            sasl_pem,
            &mut rcv_cmd,
            &mut snd_ev,
        )
        .await
        {
            TaskResult::Done(Some(stream)) => stream,
            TaskResult::Done(None) => {
                snd_ev.send(Event::Disconnected).await.unwrap();
                wait = true;
                continue;
            }
            TaskResult::Return => {
                return;
            }
            TaskResult::Reconnect(mb_port) => {
                port = mb_port.unwrap_or(port);
                wait = false;
                continue;
            }
        };

        let (mut read_half, mut write_half) = tokio::io::split(stream);

        debug!("Done");

        //
        // Do the business
        //

        // Reset the connection state
        irc_state.reset();
        // Start IRCv3 capability negotiation on every connection. Without SASL,
        // registration can proceed in parallel with CAP negotiation.
        snd_msg.try_send(wire::cap_ls()).unwrap();
        if !required_registration && server_info.sasl_auth.is_none() {
            irc_state.introduce(&mut snd_msg);
        }

        // Spawn a task for outgoing messages.
        let snd_ev_clone = snd_ev.clone();
        tokio::task::spawn_local(async move {
            let mut rcv_msg = ReceiverStream::new(rcv_msg);
            while let Some(msg) = rcv_msg.next().await {
                if let Err(io_err) = write_half.write_all(msg.as_bytes()).await {
                    debug!("IO error when writing: {io_err:?}");
                    snd_ev_clone.send(Event::IoErr(io_err)).await.unwrap();
                    return;
                }
            }
        });

        // Spawn pinger task
        let (mut pinger, rcv_ping_evs) = Pinger::new();
        let mut rcv_ping_evs = ReceiverStream::new(rcv_ping_evs).fuse();

        let mut parse_buf: Vec<u8> = Vec::with_capacity(1024);
        let mut multiline = multiline::Reassembler::default();
        let mut history = history::History::default();

        let registration_deadline = tokio::time::sleep(Duration::from_secs(15));
        pin!(registration_deadline);
        loop {
            let mut read_buf: [u8; 1024] = [0; 1024];

            select! {
                cmd = rcv_cmd.next() => {
                    match cmd {
                        None => {
                            debug!("main loop: command channel terminated from the other end");
                            // That's OK, rcv_cmd will never be ready again
                        }
                        Some(Cmd::History(channel, request, before)) => {
                            if irc_state.history_ready()
                                && let Some(command) = history.start(channel.clone(), request, before.as_deref())
                            {
                                if snd_msg.try_send(command).is_ok() {
                                    continue;
                                }
                                history.cancel(&channel);
                            }
                            snd_ev.send(Event::HistoryFailed { channel, request }).await.unwrap();
                        }
                        Some(Cmd::Msg(irc_msg)) => {
                            if !required_registration || irc_state.is_nick_accepted() {
                                snd_msg.try_send(irc_msg).unwrap();
                            }
                        }
                        Some(Cmd::Reconnect(mb_port)) => {
                            if let Some(new_port) = mb_port {
                                port = new_port;
                            }
                            wait = false;
                            continue 'connect;
                        }
                        Some(Cmd::Quit(reason)) => {
                            snd_msg.try_send(wire::quit(reason)).unwrap();
                            // This drops the sender end of the channel that the sender task
                            // uses, which in turn causes the sender task to return. Somewhat
                            // hacky?
                            return;
                        }
                    }
                }
                // It's fine to fuse() the read_half here because we restart main loop with a new
                // stream when this stream ends (either with an error, or when it's closed on the
                // remote end), so we never poll it again after it terminates.
                bytes = read_half.read(&mut read_buf).fuse() => {
                    match bytes {
                        Err(io_err) => {
                            debug!("main loop: error when reading from socket: {io_err:?}");
                            snd_ev.send(Event::IoErr(io_err)).await.unwrap();
                            snd_ev.send(Event::Disconnected).await.unwrap();
                            wait = true;
                            continue 'connect;
                        }
                        Ok(0) => {
                            debug!("main loop: read 0 bytes");
                            snd_ev.send(Event::ConnectionClosed).await.unwrap();
                            snd_ev.send(Event::Disconnected).await.unwrap();
                            wait = true;
                            continue 'connect;
                        }
                        Ok(bytes) => {
                            parse_buf.extend_from_slice(&read_buf[0..bytes]);
                            loop {
                                let before = parse_buf.len();
                                let mut playback = None;
                                let Some(msg) = wire::parse_irc_msg_with_playback(
                                    &mut parse_buf, |reference| {
                                        if history.is_playback(reference) {
                                            playback = Some(reference.to_owned());
                                            true
                                        } else {
                                            false
                                        }
                                    },
                                ) else { break };
                                let bytes = before - parse_buf.len();
                                match msg {
                                    Err(err) => {
                                        if let Some(reference) = playback {
                                            history.invalidate(&reference);
                                        } else {
                                            snd_ev.send(Event::WireError(err)).await.unwrap();
                                        }
                                    }
                                    Ok(msg) => {
                                        pinger.reset();
                                        let msg = match history.route(msg, bytes) {
                                            None => continue,
                                            Some(Event::Msg(msg)) => msg,
                                            Some(event) => {
                                                snd_ev.send(event).await.unwrap();
                                                continue;
                                            }
                                        };
                                        if irc_state.is_nickserv_ident_echo(&msg) {
                                            continue;
                                        }
                                        debug!("parsed msg: {msg:?}");
                                        let (mut msg, is_multiline) = match multiline.process(msg) {
                                            multiline::Output::Message(msg) => (msg, false),
                                            multiline::Output::Multiline(msg) => (msg, true),
                                            multiline::Output::Pending => continue,
                                        };
                                        if let Some(reason) = irc_state.registration_error(&msg) {
                                            snd_ev.send(Event::RegistrationFailed(reason)).await.unwrap();
                                            registration_failed = true;
                                            wait = true;
                                            continue 'connect;
                                        }
                                        irc_state.update(&mut msg, &mut snd_ev, &mut snd_msg);
                                        let event = if is_multiline {
                                            Event::MultilineMsg(msg)
                                        } else {
                                            Event::Msg(msg)
                                        };
                                        snd_ev.send(event).await.unwrap();
                                    }
                                }
                            }
                        }
                    }
                }
                _ = &mut registration_deadline, if required_registration && !irc_state.is_nick_accepted() => {
                    let reason = "Timed out waiting for IRC registration and required capabilities.";
                    snd_ev.send(Event::RegistrationFailed(reason.into())).await.unwrap();
                    registration_failed = true;
                    wait = true;
                    continue 'connect;
                }
                _ = history::wait_for_deadline(history.deadline()).fuse() => {
                    let (failures, barrier) = history.expire();
                    let _ = snd_msg.send(barrier).await;
                    for event in failures {
                        snd_ev.send(event).await.unwrap();
                    }
                },
                ping_ev = rcv_ping_evs.next() => {
                    match ping_ev {
                        None => {
                            debug!("Ping thread terminated unexpectedly???");
                        }
                        Some(pinger::Event::SendPing) => {
                            irc_state.send_ping(&mut snd_msg);
                        }
                        Some(pinger::Event::Disconnect) => {
                            // TODO: indicate that this is a ping timeout
                            snd_ev.send(Event::Disconnected).await.unwrap();
                            // TODO: hopefully dropping the pinger rcv end is enough to stop it?
                            wait = true;
                            continue 'connect;
                        }
                    }
                }
            }
        }
    }
}

enum TaskResult<A> {
    Done(A),
    Return,
    Reconnect(Option<u16>),
}

async fn wait_<S: StreamExt<Item = Cmd> + Unpin>(rcv_cmd: &mut S, retry: bool) -> TaskResult<()> {
    let delay = tokio::time::sleep(Duration::from_secs(RECONNECT_SECS)).fuse();
    pin!(delay);

    loop {
        select! {
            () = &mut delay, if retry => {
                return TaskResult::Done(());
            }
            cmd = rcv_cmd.next() => {
                // FIXME: This whole block is duplicated below, but it's hard to reuse because it
                // uses `continue` and `return`.
                match cmd {
                    None => {
                        // Channel closed, return from the main loop
                        return TaskResult::Return;
                    }
                    Some(Cmd::Msg(_) | Cmd::History(..)) => {
                        continue;
                    }
                    Some(Cmd::Reconnect(mb_port)) => {
                        return TaskResult::Reconnect(mb_port);
                    }
                    Some(Cmd::Quit(_)) => {
                        return TaskResult::Return;
                    }
                }
            }
        }
    }
}

async fn resolve_addr<S: StreamExt<Item = Cmd> + Unpin>(
    serv_name: String,
    port: u16,
    rcv_cmd: &mut S,
) -> TaskResult<Result<::std::vec::IntoIter<SocketAddr>, ::std::io::Error>> {
    let mut addr_iter_task =
        tokio::task::spawn_blocking(move || (serv_name.as_str(), port).to_socket_addrs()).fuse();

    loop {
        select! {
            addr_iter = &mut addr_iter_task => {
                match addr_iter {
                    Err(join_err) => {
                        // TODO (osa): Not sure about this
                        panic!("DNS thread failed: {join_err:?}");
                    }
                    Ok(ret) => {
                        return TaskResult::Done(ret);
                    }
                }
            }
            cmd = rcv_cmd.next() => {
                match cmd {
                    None => {
                        // Channel closed, return from the main loop
                        return TaskResult::Return;
                    }
                    Some(Cmd::Msg(_) | Cmd::History(..)) => {
                        continue;
                    }
                    Some(Cmd::Reconnect(mb_port)) => {
                        return TaskResult::Reconnect(mb_port);
                    }
                    Some(Cmd::Quit(_)) => {
                        return TaskResult::Return;
                    }
                }
            }
        }
    }
}

async fn try_connect<S: StreamExt<Item = Cmd> + Unpin>(
    addrs: Vec<SocketAddr>,
    serv_name: &str,
    use_tls: bool,
    sasl_pem: Option<&Vec<u8>>,
    rcv_cmd: &mut S,
    snd_ev: &mut mpsc::Sender<Event>,
) -> TaskResult<Option<Stream>> {
    let connect_task = async move {
        for addr in addrs {
            snd_ev.send(Event::Connecting(addr)).await.unwrap();
            let mb_stream = if use_tls {
                Stream::new_tls(addr, serv_name, sasl_pem).await
            } else {
                Stream::new_tcp(addr).await
            };
            match mb_stream {
                Err(err) => {
                    snd_ev.send(Event::from(err)).await.unwrap();
                }
                Ok(stream) => {
                    return Some(stream);
                }
            }
        }

        None
    };

    let connect_task = connect_task.fuse();
    pin!(connect_task);

    loop {
        select! {
            stream = &mut connect_task => {
                return TaskResult::Done(stream);
            }
            cmd = rcv_cmd.next() => {
                match cmd {
                    None => {
                        // Channel closed, return from the main loop
                        return TaskResult::Return;
                    }
                    Some(Cmd::Msg(_) | Cmd::History(..)) => {
                        continue;
                    }
                    Some(Cmd::Reconnect(mb_port)) => {
                        return TaskResult::Reconnect(mb_port);
                    }
                    Some(Cmd::Quit(_)) => {
                        return TaskResult::Return;
                    }
                }
            }
        }
    }
}
