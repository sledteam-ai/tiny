//! IRC registration for a managed Sledteam connection.

use libtiny_client::{Client, Event, ServerInfo};
use tokio::sync::mpsc;

pub(crate) fn connect(mut server: ServerInfo) -> (Client, mpsc::Receiver<Event>) {
    server.realname = crate::config::DEFAULT_REALNAME.into();
    server.user = None;
    Client::new_with_registration(
        server,
        connection_nick,
        &["sledteam/musher", "message-tags"],
    )
}

fn connection_nick() -> String {
    format!("sled-{}", ulid::Ulid::new())
}
