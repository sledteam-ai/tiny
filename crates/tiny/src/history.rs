//! Request playback for joined Terrain tabs and decode Vocal's recorded utterances.

use libtiny_client::HistoryPage;
use libtiny_common::{MsgSource, clock};
use libtiny_tui::{HistoryCursor, HistoryEntry};
use libtiny_wire::{Cmd, Msg, Pfx};
use time::{OffsetDateTime, PrimitiveDateTime, macros::format_description};

use crate::{conn::Client, sledteam_session::is_canonical_ulid, ui::UI};

pub(crate) fn request_focused(ui: &UI, client: &dyn Client) {
    if let Some(source) = ui.current_tab() {
        request_for(ui, client, &source);
    }
}

pub(crate) fn request_for(ui: &UI, client: &dyn Client, source: &MsgSource) {
    let MsgSource::Chan { serv, chan } = source else {
        return;
    };
    if serv == client.get_serv_name() && ui.is_terrain(serv, chan) && ui.joins.is_joined(serv, chan)
    {
        ui.request_initial_history(serv, chan, |request| {
            client.request_history(chan, request, None)
        });
    }
}

pub(crate) fn request_older(ui: &UI, clients: &[libtiny_client::Client], source: &MsgSource) {
    let MsgSource::Chan { serv, chan } = source else {
        return;
    };
    if ui.is_terrain(serv, chan)
        && ui.joins.is_joined(serv, chan)
        && let Some(client) = clients.iter().find(|client| client.get_serv_name() == serv)
    {
        ui.request_older_history(serv, chan, |request, before| {
            client.request_history(chan, request, before)
        });
    }
}

pub(crate) fn display(ui: &UI, serv: &str, page: HistoryPage) {
    if !ui.is_terrain(serv, &page.channel) || !ui.joins.is_joined(serv, &page.channel) {
        return;
    }
    let Some(entries) = page
        .messages
        .into_iter()
        .map(|message| decode(ui, serv, message))
        .collect::<Option<Vec<_>>>()
    else {
        ui.history_failed(serv, &page.channel, page.request);
        return;
    };
    let cursor = HistoryCursor {
        oldest_id: entries.first().map(|entry| entry.id.clone()),
        exhausted: page.exhausted,
    };
    let mut seen = std::collections::HashSet::with_capacity(entries.len());
    let entries = entries
        .into_iter()
        .filter(|entry| seen.insert(entry.id.clone()))
        .collect();
    ui.insert_history(serv, &page.channel, page.request, cursor, entries);
}

fn decode(ui: &UI, serv: &str, message: Msg) -> Option<HistoryEntry> {
    let id = message
        .tag_value("msgid")
        .filter(|id| is_canonical_ulid(id))?
        .to_owned();
    let timestamp = server_time(message.tag_value("time")?)?;
    let recorded_name = message.tag_value("sledteam/role-name").map(str::to_owned);
    let (Some(Pfx::User { nick, .. } | Pfx::Ambiguous(nick)), Cmd::PRIVMSG { msg: body, .. }) =
        (message.pfx, message.cmd)
    else {
        return None;
    };
    let (recorded_name, body) = match (recorded_name, ui.historical_musher_label(serv, &nick)) {
        (Some(_), Some(label)) => (
            Some(label.to_owned()),
            crate::irc_chat::display_address(ui, serv, &body).into_owned(),
        ),
        (recorded_name, _) => (recorded_name, body),
    };
    let speaker_color = ui.speaker_color(serv, &nick, None, false);
    Some(HistoryEntry {
        speaker_color,
        id,
        sender: nick,
        recorded_name,
        body,
        timestamp,
    })
}

pub(crate) fn server_time(value: &str) -> Option<OffsetDateTime> {
    let format = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]Z"
    );
    let timestamp = PrimitiveDateTime::parse(value, format).ok()?.assume_utc();
    Some(clock::to_local(timestamp))
}
