//! Advisory command presentation scoped to one confirmed Channel membership.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use libtiny_common::{ChanNameRef, CommandInfo, MsgSource};
use serde::Deserialize;

use super::{Continuation, PendingRequests};
use crate::{cmd::sledteam, conn::Client, ui::UI};

const REQUEST: &str = "context commands";
pub(super) const RESPONSE: &str = "context.commands";
const DEADLINE: Duration = Duration::from_secs(30);

type Entries = Vec<CommandInfo<String>>;

#[derive(Clone, Default)]
pub(crate) struct Catalogues(Rc<RefCell<HashMap<MsgSource, Entries>>>);

impl Catalogues {
    pub(crate) fn entries(&self, source: &MsgSource) -> Entries {
        self.0.borrow().get(source).cloned().unwrap_or_default()
    }
}

pub(crate) fn request(ui: &UI, client: &dyn Client, source: &MsgSource) {
    let MsgSource::Chan { serv, chan } = source else {
        return;
    };
    if client.get_serv_name() != serv
        || !ui.is_managed_server(serv)
        || !ui.joins.is_joined(serv, chan)
        || !ui.chan_tab_exists(serv, chan)
    {
        return;
    }
    let Some(origin) = sledteam::invocation_origin(source, true) else {
        return;
    };
    let id = ulid::Ulid::new().to_string();
    let packet = sledteam::encode_request(REQUEST, &id, Some(origin));
    if !client.sledserv_request_fits(&packet, Some(origin))
        || !ui.sledserv_requests.record_catalogue(source, &id)
    {
        return;
    }
    client.send_sledserv_request(&packet, Some(origin));
    let ui = ui.clone();
    let source = source.clone();
    let expiry = ui.deadline(tokio::time::Instant::now() + DEADLINE);
    tokio::task::spawn_local(async move {
        if expiry.await
            && ui
                .sledserv_requests
                .remove_catalogue(|entry| entry.request_id == id)
            && let MsgSource::Chan { serv, chan } = source
        {
            invalidate_channel(&ui, &serv, &chan);
            ui.draw();
        }
    });
}

impl PendingRequests {
    fn record_catalogue(&self, source: &MsgSource, id: &str) -> bool {
        if self.inner.borrow().iter().any(|entry| {
            matches!(entry.continuation, Continuation::Catalogue) && entry.origin == *source
        }) {
            return false;
        }
        self.record_with_continuation(source.clone(), REQUEST, id, Continuation::Catalogue)
    }

    fn remove_catalogue(&self, matches: impl Fn(&super::PendingRequest) -> bool) -> bool {
        let mut pending = self.inner.borrow_mut();
        let before = pending.len();
        pending.retain(|entry| {
            !matches!(entry.continuation, Continuation::Catalogue) || !matches(entry)
        });
        pending.len() != before
    }
}

pub(crate) fn store(ui: &UI, source: MsgSource, entries: Entries) {
    if let MsgSource::Chan { serv, chan } = &source
        && ui.joins.is_joined(serv, chan)
        && ui.chan_tab_exists(serv, chan)
    {
        ui.set_channel_commands(serv, chan, &entries);
        ui.catalogues.0.borrow_mut().insert(source, entries);
    }
}

pub(crate) fn invalidate_channel(ui: &UI, serv: &str, chan: &ChanNameRef) {
    let source = MsgSource::Chan {
        serv: serv.to_owned(),
        chan: chan.to_owned(),
    };
    ui.sledserv_requests
        .remove_catalogue(|entry| entry.origin == source);
    if ui.catalogues.0.borrow_mut().remove(&source).is_some() {
        ui.set_channel_commands(serv, chan, &[]);
    }
}

pub(crate) fn invalidate_server(ui: &UI, serv: &str) {
    ui.sledserv_requests
        .remove_catalogue(|entry| entry.origin.serv_name() == serv);
    ui.catalogues.0.borrow_mut().retain(|source, _| {
        if let MsgSource::Chan { serv: server, chan } = source
            && server == serv
        {
            ui.set_channel_commands(serv, chan, &[]);
            return false;
        }
        true
    });
}

pub(super) fn decode(data: serde_json::Value) -> Option<Entries> {
    #[derive(Deserialize)]
    struct Catalogue {
        commands: Vec<Entry>,
    }

    #[derive(Deserialize)]
    struct Entry {
        form: String,
        summary: String,
    }

    let catalogue: Catalogue = serde_json::from_value(data).ok()?;
    catalogue
        .commands
        .into_iter()
        .map(|entry| {
            let name = match entry.form.as_str() {
                "/whoa" => "whoa",
                form => form.strip_prefix('/')?.strip_suffix(" <name>")?,
            };
            if name.is_empty()
                || entry.summary.trim().is_empty()
                || entry.form.contains(char::is_control)
                || entry.summary.contains(char::is_control)
            {
                return None;
            }
            Some(CommandInfo {
                name: name.to_owned(),
                usage: entry.form,
                summary: entry.summary,
                section: Some(crate::command_metadata::TERRAIN),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::history_tests::{Fixture, SERV, run, run_with_timeout, wait_for};
    use libtiny_common::{ChanName, MsgSource};
    use serde_json::{Value, json};
    use term_input::Key;

    const EXPEDITION: &str = "#01J00000000000000000000003";
    const TRAIL: &str = "#01J00000000000000000000001";
    const SPAN: &str = "#01J00000000000000000000002";

    async fn request(fixture: &mut Fixture, channel: &str) -> Value {
        let wire = fixture
            .read_until(
                |line| line.contains(r#""command":"context commands""#),
                true,
            )
            .await;
        let prefix = format!("@+sledteam/origin={} PRIVMSG SledServ :", &channel[1..]);
        let request: Value = serde_json::from_str(wire.strip_prefix(&prefix).unwrap()).unwrap();
        assert_eq!(request["origin"], &channel[1..]);
        request
    }

    async fn reply(fixture: &mut Fixture, request: &Value, commands: Value) {
        let packet = json!({
            "schema_version": 1, "command": "context.commands", "status": "ok",
            "request_id": request["request_id"], "data": { "commands": commands }
        });
        fixture
            .send(&[format!(
                ":SledServ!sled@localhost PRIVMSG {} :{packet}",
                fixture.nick()
            )])
            .await;
        fixture.expect_no_history().await;
    }

    fn source(channel: &str) -> MsgSource {
        MsgSource::Chan {
            serv: SERV.to_owned(),
            chan: ChanName::new(channel.to_owned()),
        }
    }

    async fn enter(fixture: &Fixture, form: &str) {
        for ch in form.chars().chain(['\r']) {
            fixture.scroll(Key::Char(ch)).await;
        }
    }

    #[test]
    fn help_and_completion_follow_the_catalogue_for_each_conversation() {
        run(async {
            let mut fixture = Fixture::connect("").await;
            fixture
                .tui
                .set_command_completions(crate::command_metadata::sledteam_commands());
            let child_trail = json!({"form":"/hike <name>","summary":"Establish and join a Trail"});
            let child_span = json!({"form":"/hike <name>","summary":"Establish and join a Span"});
            let sibling =
                json!({"form":"/hike trail <name>","summary":"Establish and join a Trail"});
            for (channel, commands) in [
                (
                    EXPEDITION,
                    json!([child_trail, {"form":"/hike expedition <name>","summary":"Establish and join an Expedition"}]),
                ),
                (TRAIL, json!([child_span, sibling])),
                ("#01J00000000000000000000004", json!([sibling])),
                (
                    SPAN,
                    json!([{"form":"/whoa","summary":"Conclude this Span"}]),
                ),
                ("#01J00000000000000000000005", json!([])),
            ] {
                fixture.join(channel).await;
                let lookup = request(&mut fixture, channel).await;
                fixture
                    .ui
                    .focus_chan_tab(SERV, &ChanName::new(channel.into()));
                fixture.ui.draw();
                let conversation = fixture.screen();

                enter(&fixture, "/?").await;
                wait_for(|| fixture.screen().contains("Command help")).await;
                assert!(fixture.screen().contains("/ets"));
                assert!(!fixture.screen().contains("hike <name>"));

                reply(&mut fixture, &lookup, commands.clone()).await;
                let help = fixture.screen();
                let entries = commands.as_array().unwrap();
                for form in [
                    "/whoa",
                    "/hike <name>",
                    "/hike trail <name>",
                    "/hike expedition <name>",
                ] {
                    assert_eq!(
                        help.contains(form),
                        entries.iter().any(|entry| entry["form"] == form)
                    );
                }
                fixture.scroll(Key::Esc).await;
                wait_for(|| fixture.screen() == conversation).await;

                for (prefix, form, summary) in [
                    ("wh", "/whoa", "Conclude this Span"),
                    ("hike t", "/hike trail <name>", "Establish and join a Trail"),
                    (
                        "hike e",
                        "/hike expedition <name>",
                        "Establish and join an Expedition",
                    ),
                ] {
                    fixture.scroll(Key::Char('/')).await;
                    let refresh = request(&mut fixture, channel).await;
                    reply(&mut fixture, &refresh, commands.clone()).await;
                    wait_for(|| fixture.screen().contains("Explain this channel’s purpose")).await;
                    let completion = fixture.screen();
                    assert_eq!(
                        completion.contains("/hike"),
                        entries
                            .iter()
                            .any(|e| e["form"].as_str().unwrap().starts_with("/hike"))
                    );
                    assert_eq!(completion.contains("/whoa"), channel == SPAN);
                    for ch in prefix.chars() {
                        fixture.scroll(Key::Char(ch)).await;
                    }
                    wait_for(|| fixture.screen().contains(&format!("/{prefix}"))).await;
                    assert_eq!(
                        fixture.screen().contains(summary),
                        entries.iter().any(|entry| entry["form"] == form)
                    );
                    fixture.scroll(Key::Esc).await;
                    fixture.scroll(Key::Ctrl('a')).await;
                    fixture.scroll(Key::Ctrl('k')).await;
                    wait_for(|| fixture.screen() == conversation).await;
                }
            }
        });
    }

    #[test]
    fn failed_or_expired_refresh_discards_cached_eligibility() {
        run_with_timeout(std::time::Duration::from_secs(45), async {
            let mut fixture = Fixture::connect("").await;
            fixture.join(TRAIL).await;
            let initial = request(&mut fixture, TRAIL).await;
            let entries = json!([{"form":"/hike <name>","summary":"Establish and join a Span"}]);
            reply(&mut fixture, &initial, entries.clone()).await;

            enter(&fixture, "/help").await;
            let refresh = request(&mut fixture, TRAIL).await;
            let packet = json!({
                "schema_version": 1, "request_id": refresh["request_id"],
                "command": "context.commands", "status": "error",
                "error": {"code": "origin_unavailable", "message": "Unable to resolve origin"}
            });
            fixture
                .send(&[format!(
                    ":SledServ!sled@localhost PRIVMSG {} :{packet}",
                    fixture.nick()
                )])
                .await;
            fixture.expect_no_history().await;
            assert!(fixture.ui.catalogues.entries(&source(TRAIL)).is_empty());
            fixture.scroll(Key::Esc).await;

            enter(&fixture, "/help").await;
            let retry = request(&mut fixture, TRAIL).await;
            reply(&mut fixture, &retry, entries.clone()).await;
            assert_eq!(fixture.ui.catalogues.entries(&source(TRAIL)).len(), 1);
            fixture.scroll(Key::Esc).await;

            enter(&fixture, "/help").await;
            let expired = request(&mut fixture, TRAIL).await;
            tokio::time::pause();
            tokio::time::advance(super::DEADLINE + std::time::Duration::from_millis(1)).await;
            tokio::time::resume();
            wait_for(|| fixture.ui.catalogues.entries(&source(TRAIL)).is_empty()).await;
            reply(&mut fixture, &expired, entries).await;
            assert!(fixture.ui.catalogues.entries(&source(TRAIL)).is_empty());
        });
    }

    #[test]
    fn catalogue_stays_with_the_confirmed_channel_across_focus_departure_and_reconnect() {
        run(async {
            let mut fixture = Fixture::connect("").await;
            fixture
                .tui
                .set_command_completions(crate::command_metadata::sledteam_commands());
            let mut other = Fixture::connect("").await;
            fixture.join(TRAIL).await;
            other.join(TRAIL).await;
            let trail = request(&mut fixture, TRAIL).await;
            let _other_trail = request(&mut other, TRAIL).await;
            fixture.join(SPAN).await;
            let span = request(&mut fixture, SPAN).await;

            let entries = json!([
                {"form":"/hike <name>","summary":"Establish and join a Span"},
                {"form":"/hike trail <name>","summary":"Establish and join a Trail"}
            ]);
            reply(&mut fixture, &span, json!([])).await;
            reply(&mut fixture, &trail, entries.clone()).await;
            assert!(fixture.ui.catalogues.entries(&source(SPAN)).is_empty());
            assert_eq!(fixture.ui.catalogues.entries(&source(TRAIL)).len(), 2);
            assert!(other.ui.catalogues.entries(&source(TRAIL)).is_empty());

            enter(&fixture, "/??").await;
            wait_for(|| fixture.screen().contains("Sledteam Commands:")).await;
            assert!(!fixture.screen().contains("hike <name>"));
            let span_refresh = request(&mut fixture, SPAN).await;
            reply(&mut fixture, &span_refresh, json!([])).await;

            fixture
                .ui
                .focus_chan_tab(SERV, &ChanName::new(TRAIL.into()));
            for ch in "/hike t".chars() {
                fixture.scroll(Key::Char(ch)).await;
            }
            wait_for(|| fixture.screen().contains("Establish and join a Trail")).await;
            fixture.scroll(Key::Esc).await;
            fixture.scroll(Key::Ctrl('a')).await;
            fixture.scroll(Key::Ctrl('k')).await;
            enter(&fixture, "/help").await;
            fixture.scroll(Key::Char('\r')).await;
            wait_for(|| fixture.screen().contains("/hike <name>")).await;
            let refreshed = request(&mut fixture, TRAIL).await;
            reply(&mut fixture, &refreshed, json!([entries[1].clone()])).await;
            wait_for(|| !fixture.screen().contains("/hike <name>")).await;
            assert!(fixture.screen().contains("/hike trail <name>"));
            assert_eq!(fixture.ui.catalogues.entries(&source(TRAIL)).len(), 1);
            fixture.scroll(Key::Esc).await;
            wait_for(|| !fixture.screen().contains("Command help")).await;

            fixture
                .send(&[format!(":{}!u@h PART {TRAIL}", fixture.nick())])
                .await;
            fixture.expect_no_history().await;
            assert!(fixture.ui.catalogues.entries(&source(TRAIL)).is_empty());

            fixture.join(TRAIL).await;
            let reopened = request(&mut fixture, TRAIL).await;
            reply(&mut fixture, &trail, entries.clone()).await;
            assert!(fixture.ui.catalogues.entries(&source(TRAIL)).is_empty());
            reply(&mut fixture, &reopened, entries.clone()).await;
            assert_eq!(fixture.ui.catalogues.entries(&source(TRAIL)).len(), 2);

            fixture.reconnect("").await;
            fixture.join(TRAIL).await;
            let replacement = request(&mut fixture, TRAIL).await;
            reply(&mut fixture, &reopened, entries.clone()).await;
            assert!(fixture.ui.catalogues.entries(&source(TRAIL)).is_empty());
            reply(&mut fixture, &replacement, entries).await;
            assert_eq!(fixture.ui.catalogues.entries(&source(TRAIL)).len(), 2);
        });
    }
}
