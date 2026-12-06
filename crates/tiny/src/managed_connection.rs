//! IRC registration for a managed Sledteam connection.

use libtiny_client::{Client, Event, ServerInfo};
use tokio::sync::mpsc;

pub(crate) fn connect(server: ServerInfo) -> (Client, mpsc::Receiver<Event>) {
    Client::new_with_registration(
        server,
        connection_nick,
        &["sledteam/musher", "message-tags"],
    )
}

fn connection_nick() -> String {
    format!("tiny-{}", ulid::Ulid::new())
}
