//! Connection task owns arrival timers and stops them with its lifetime.
use crate::{
    conn::{Client, handle_conn_ev},
    ui::UI,
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::{StreamExt, wrappers::ReceiverStream};
const INTENTIONAL_SHUTDOWN_LINGER: Duration = Duration::from_millis(600);

pub(crate) async fn task(
    rcv_ev: mpsc::Receiver<libtiny_client::Event>,
    ui: UI,
    client: Box<dyn Client>,
) {
    task_with_linger(rcv_ev, ui, client, INTENTIONAL_SHUTDOWN_LINGER).await;
}

pub(crate) async fn task_with_linger(
    rcv_ev: mpsc::Receiver<libtiny_client::Event>,
    ui: UI,
    client: Box<dyn Client>,
    intentional_shutdown_linger: Duration,
) {
    let _connection_lifetime =
        crate::sledserv::ConnectionLifetime::begin(&ui, client.get_serv_name());
    let mut rcv_ev = ReceiverStream::new(rcv_ev);
    let mut interrupted = false;
    let mut retries = 0u64;
    let mut focus = ui
        .is_managed_server(client.get_serv_name())
        .then(|| ui.subscribe_focus())
        .flatten();
    let mut arrival: Option<crate::camp_arrival::PendingArrival> = None;
    loop {
        let ev = tokio::select! {
            // Process already queued invalidations before a due presentation timer.
            biased;
            ev = rcv_ev.next() => match ev {
                Some(ev) => ev,
                None => return,
            },
            changed = async {
                match &mut focus {
                    Some(focus) => focus.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if !_connection_lifetime.is_current() {
                    return;
                }
                let Some(source) = changed else { return; };
                crate::history::request_for(&ui, &*client, &source);
                crate::sledserv::catalogue::request(&ui, &*client, &source);
                continue;
            }
            _ = async {
                match &arrival {
                    Some(pending) => tokio::time::sleep_until(pending.deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                if _connection_lifetime.is_current() {
                    if let Some(pending) = arrival.take() {
                        pending.deliver(&ui, &*client);
                        ui.draw();
                    }
                } else {
                    return;
                }
                continue;
            }
        };
        if !_connection_lifetime.is_current() {
            return;
        }
        let camp = crate::camp_arrival::own_join_channel(&ev, &*client);
        use libtiny_client::Event;
        let connected = matches!(ev, Event::Connected);
        let failure = match &ev {
            Event::IoErr(error) => Some(("io", Some(error.kind()))),
            Event::ConnectionClosed => Some(("remote_close", None)),
            Event::TlsErr(_) => Some(("tls", None)),
            Event::CantResolveAddr => Some(("resolve", None)),
            Event::RegistrationFailed(_) => Some(("registration", None)),
            Event::Disconnected => Some(("disconnected", None)),
            _ => None,
        };
        let retry = matches!(ev, Event::Disconnected);
        if handle_conn_ev(&ui, &*client, ev) {
            ui.camp_arrival.cancel();
            // Let the application-wide quit event send the sole Client::quit command.
            tokio::time::sleep(intentional_shutdown_linger).await;
            ui.clear_terminal_on_exit();
            ui.quit(None);
            return;
        }
        if ui.is_managed_server(client.get_serv_name()) {
            if connected {
                if interrupted {
                    crate::diagnostics::record(
                        "info",
                        format_args!("Vocal connection recovered retries={retries}"),
                    );
                } else {
                    crate::diagnostics::record("debug", format_args!("Vocal connected"));
                }
                interrupted = false;
                retries = 0;
            } else if let Some((stage, kind)) = failure {
                if retry {
                    retries = retries.saturating_add(1);
                }
                let level = if !interrupted || (retry && retries.is_multiple_of(10)) {
                    "warn"
                } else {
                    "debug"
                };
                crate::diagnostics::record(
                    level,
                    format_args!(
                        "Vocal connection interrupted stage={stage} kind={kind:?} retries={retries}"
                    ),
                );
                interrupted = true;
            }
        }
        ui.draw();
        crate::history::request_focused(&ui, &*client);
        // draw/present has flushed the focused camp before starting its reading interval.
        if let Some(channel) = camp {
            if ui.take_initial_camp_hint(client.get_serv_name(), &channel) {
                arrival = ui
                    .camp_arrival
                    .schedule(&ui, client.get_serv_name(), channel);
            }
        }
    }
}
