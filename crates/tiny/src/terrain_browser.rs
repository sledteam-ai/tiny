//! The Terrain modal uses the same correlated SledServ requests as slash commands.

use std::time::Duration;

use libtiny_common::{MsgSource, TerrainAction};
use libtiny_tui::{TerrainInventory, TerrainNode};
use serde::Deserialize;
use serde_json::Value;

use super::UI;
use crate::conn::Client;

pub(crate) const INVENTORY_COMMAND: &str = "travel.terrain.browse";
pub(crate) const SUBTREE_COMMAND: &str = "travel.expedition.subtree";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct BrowserRequest {
    pub(crate) invocation: String,
    pub(crate) expedition: Option<String>,
}

impl BrowserRequest {
    pub(crate) fn response_command(&self) -> &'static str {
        if self.expedition.is_some() {
            SUBTREE_COMMAND
        } else {
            INVENTORY_COMMAND
        }
    }
}

pub(crate) fn open(ui: &UI, client: Option<&dyn Client>, origin: MsgSource) {
    let invocation = ulid::Ulid::new().to_string();
    ui.ui
        .open_terrain_browser(invocation.clone(), origin.serv_name().to_owned());
    send(
        ui,
        client,
        origin,
        invocation.clone(),
        BrowserRequest {
            invocation,
            expedition: None,
        },
    );
}

pub(super) fn act(
    ui: &UI,
    clients: &[libtiny_client::Client],
    invocation: String,
    action: TerrainAction,
) {
    let server = match &action {
        TerrainAction::Expand { .. } => ui.ui.terrain_browser_server(&invocation),
        TerrainAction::Open { tract, .. } => ui.ui.terrain_access_server(&invocation, tract),
    };
    let Some(serv) = server else {
        return;
    };
    let client = clients
        .iter()
        .find(|client| client.get_serv_name() == serv)
        .map(|client| client as &dyn Client);
    match action {
        TerrainAction::Expand { expedition } => expand(ui, client, serv, invocation, expedition),
        TerrainAction::Open { tract, label } => {
            let tui = ui.ui.clone();
            // Nodes have already been validated when their correlated replies were applied.
            ui.set_sledteam_channel_label(&serv, &tract, label);
            crate::joins::access_canonical(ui, client, &serv, &tract, {
                let tract = tract.clone();
                move |result| tui.finish_terrain_access(&invocation, &tract, result.into_result())
            });
        }
    }
}

fn expand(
    ui: &UI,
    client: Option<&dyn Client>,
    serv: String,
    invocation: String,
    expedition: String,
) {
    send(
        ui,
        client,
        MsgSource::Serv { serv },
        ulid::Ulid::new().to_string(),
        BrowserRequest {
            invocation,
            expedition: Some(expedition),
        },
    );
}

fn send(
    ui: &UI,
    client: Option<&dyn Client>,
    origin: MsgSource,
    request_id: String,
    request: BrowserRequest,
) {
    let Some(client) = client.filter(|client| client.is_nick_accepted()) else {
        return apply(ui, request, Err("Vocal is disconnected.".into()));
    };
    let command = match &request.expedition {
        Some(id) => format!("expedition subtree {id}"),
        None => "terrain browse".to_owned(),
    };
    let envelope = serde_json::json!({
        "schema_version": 1,
        "request_id": request_id,
        "command": command,
        "origin": null,
    })
    .to_string();
    if !client.sledserv_request_fits(&envelope, None) {
        return apply(ui, request, Err("Unable to request Terrain.".into()));
    }
    ui.sledserv_requests
        .record_browser(origin, &request_id, request);
    client.send_sledserv_request(&envelope, None);

    let expiry = ui.deadline(tokio::time::Instant::now() + REQUEST_TIMEOUT);
    let ui = ui.clone();
    tokio::task::spawn_local(async move {
        if expiry.await
            && let Some(request) = ui.sledserv_requests.expire_browser(&request_id)
        {
            apply(&ui, request, Err("Terrain request timed out.".into()));
        }
    });
}

pub(super) fn apply(ui: &UI, request: BrowserRequest, result: Result<Option<Value>, String>) {
    let invalid = || "SledServ returned invalid Terrain data.".to_owned();
    match request.expedition {
        None => {
            let inventory = result.and_then(|data| {
                let inventory: TerrainInventory =
                    serde_json::from_value(data.ok_or_else(invalid)?).map_err(|_| invalid())?;
                let mut ids = std::collections::HashSet::new();
                if !inventory
                    .roots
                    .iter()
                    .all(|node| valid_node(node, 0, &mut ids))
                    || !valid_occupancy(&inventory)
                {
                    return Err(invalid());
                }
                Ok(inventory)
            });
            ui.ui.terrain_inventory(&request.invocation, inventory);
        }
        Some(expedition) => {
            #[derive(Deserialize)]
            struct Subtree {
                expedition_id: String,
                trails: Vec<TerrainNode>,
            }
            let subtree = result.and_then(|data| {
                let subtree: Subtree =
                    serde_json::from_value(data.ok_or_else(invalid)?).map_err(|_| invalid())?;
                let mut ids = std::collections::HashSet::from([expedition.as_str()]);
                if subtree.expedition_id != expedition
                    || !subtree
                        .trails
                        .iter()
                        .all(|trail| valid_node(trail, 1, &mut ids))
                {
                    return Err(invalid());
                }
                Ok(subtree.trails)
            });
            ui.ui
                .terrain_subtree(&request.invocation, &expedition, subtree);
        }
    }
}

fn valid_node<'a>(
    node: &'a TerrainNode,
    depth: u8,
    ids: &mut std::collections::HashSet<&'a str>,
) -> bool {
    crate::sledteam_session::is_canonical_ulid(&node.ulid)
        && !node.name.trim().is_empty()
        && node
            .channel_label
            .as_ref()
            .is_none_or(|label| !label.trim().is_empty())
        && ids.insert(&node.ulid)
        && match &node.children {
            None => depth == 0,
            Some(children) if depth == 2 => children.is_empty(),
            Some(children) => children
                .iter()
                .all(|child| valid_node(child, depth + 1, ids)),
        }
}

fn valid_occupancy(inventory: &TerrainInventory) -> bool {
    let root = |id: &String| {
        inventory
            .roots
            .iter()
            .find(|node| node.ulid == *id)
            .and_then(|node| node.children.as_ref())
    };
    match inventory.occupied.as_slice() {
        [] => true,
        [id] => root(id).is_some(),
        [expedition, trail] => {
            root(expedition).is_some_and(|children| children.iter().any(|node| node.ulid == *trail))
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "terrain_browser_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "terrain_access_tests.rs"]
mod access_tests;
