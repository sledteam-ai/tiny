//! Sledteam launch-session presentation and conversational integrity policy.
//!
//! The snapshot is a one-shot managed launch input. Canonical IRC channel names
//! remain the keys; terrain kinds and labels exist only for presentation.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, btree_map::Entry};
use std::rc::Rc;

use libtiny_common::{ChanName, ChanNameRef};
use serde::de::{Error, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

const SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, Default)]
pub(crate) struct SledteamSession {
    terrain: Vec<TerrainChannel>,
    musher_nick: String,
    mushbot_nick: Option<String>,
    colours: ParticipantColours,
    participants: Rc<BTreeMap<String, String>>,
    initial_camp_hint: Rc<RefCell<Option<ChanName>>>,
    initial_focus: Option<ChanName>,
    pending_startup_joins: Rc<RefCell<HashSet<ChanName>>>,
    labels: Rc<RefCell<HashMap<ChanName, String>>>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum BrightColour {
    Red = 9,
    Green = 10,
    Yellow = 11,
    Blue = 12,
    Magenta = 13,
    Cyan = 14,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ParticipantColours {
    musher: BrightColour,
    mushbot: BrightColour,
}

impl Default for ParticipantColours {
    fn default() -> Self {
        Self {
            musher: BrightColour::Blue,
            mushbot: BrightColour::Yellow,
        }
    }
}

#[derive(Debug, Clone)]
struct TerrainChannel {
    channel: ChanName,
    kind: TerrainKind,
}

#[derive(Debug, Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TerrainKind {
    Expedition,
    Trail,
    Span,
}

impl SledteamSession {
    // Only identities supplied by the session or resolved through SledServ are
    // conversational terrain. Never classify arbitrary IRC channels by their spelling.
    pub(crate) fn utterance_rejection(
        &self,
        source: &libtiny_common::MsgSource,
        error: libtiny_client::MultilineError,
    ) -> Option<String> {
        let chan = match source {
            libtiny_common::MsgSource::Chan { chan, .. } => chan.as_ref(),
            // `/msg` routes its explicit target through the query submission path.
            libtiny_common::MsgSource::User { nick, .. } => ChanNameRef::new(nick),
            libtiny_common::MsgSource::Serv { .. } => return None,
        };
        let managed_direct = match source {
            libtiny_common::MsgSource::User { nick, .. } => self
                .participants
                .keys()
                .any(|key| key.eq_ignore_ascii_case(nick)),
            _ => false,
        };
        if !managed_direct && !self.labels.borrow().contains_key(chan) {
            return None;
        }
        let reason = match error {
            libtiny_client::MultilineError::Unavailable => {
                "IRCv3 multiline capability is unavailable".to_owned()
            }
            libtiny_client::MultilineError::CannotFrame {
                max_bytes,
                max_lines,
            } => format!(
                "the composition cannot be framed within the negotiated limits ({max_bytes} bytes, {max_lines} fragments)"
            ),
        };
        Some(format!(
            "Cannot send utterance intact: {reason}. Nothing was sent; the composition is restored in the composer for editing or retry."
        ))
    }

    pub(crate) fn parse(json: &str) -> Result<Self, String> {
        let snapshot: SnapshotWire = serde_json::from_str(json)
            .map_err(|error| format!("invalid Sledteam session snapshot: {error}"))?;
        if snapshot.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "unsupported Sledteam session schema_version {}; expected {SCHEMA_VERSION}",
                snapshot.schema_version
            ));
        }

        for (nick, label) in &snapshot.participants {
            if !nick.strip_prefix("role-").is_some_and(is_canonical_ulid) {
                return Err(format!("participant nickname is not canonical: {nick:?}"));
            }
            if label.trim().is_empty() {
                return Err(format!("participant {nick} has a blank label"));
            }
        }
        if !snapshot.participants.contains_key(&snapshot.musher_nick) {
            return Err("musher_nick must name a launch participant".to_owned());
        }
        if let Some(nick) = &snapshot.mushbot_nick
            && (nick == &snapshot.musher_nick || !snapshot.participants.contains_key(nick))
        {
            return Err("mushbot_nick must name a separate launch participant".to_owned());
        }
        let mut session = Self {
            musher_nick: snapshot.musher_nick,
            mushbot_nick: snapshot.mushbot_nick,
            colours: snapshot.colours,
            participants: Rc::new(snapshot.participants),
            ..Self::default()
        };
        for entry in snapshot.terrain {
            let id = entry
                .channel
                .strip_prefix('#')
                .ok_or_else(|| format!("terrain channel is not canonical: {:?}", entry.channel))?;
            if !is_canonical_ulid(id) {
                return Err(format!(
                    "terrain channel is not canonical: {:?}",
                    entry.channel
                ));
            }
            if entry.label.trim().is_empty() {
                return Err(format!(
                    "terrain channel {} has a blank label",
                    entry.channel
                ));
            }
            let channel = ChanName::new(entry.channel);
            if session.labels.borrow().contains_key(&channel) {
                return Err(format!("duplicate terrain channel {}", channel.display()));
            }
            session
                .labels
                .borrow_mut()
                .insert(channel.clone(), entry.label);
            session.terrain.push(TerrainChannel {
                channel,
                kind: entry.kind,
            });
        }
        if let Some(channel) = snapshot.initial_camp_hint {
            let channel = ChanName::new(channel);
            if !session
                .terrain
                .iter()
                .any(|entry| entry.channel == channel && entry.kind == TerrainKind::Expedition)
            {
                return Err("initial camp hint must name a launch Expedition channel".to_owned());
            }
            *session.initial_camp_hint.borrow_mut() = Some(channel);
        }
        if let Some(channel) = snapshot.initial_focus {
            let channel = ChanName::new(channel);
            if !session.labels.borrow().contains_key(&channel) {
                return Err("initial focus must name a launch Terrain channel".to_owned());
            }
            *session.pending_startup_joins.borrow_mut() = session.channels().into_iter().collect();
            session.initial_focus = Some(channel);
        }
        Ok(session)
    }

    pub(crate) fn musher_nick(&self) -> &str {
        &self.musher_nick
    }

    pub(crate) fn musher_colour(&self) -> u8 {
        self.colours.musher as u8
    }

    pub(crate) fn mushbot_colour(&self, nick: &str) -> Option<u8> {
        self.mushbot_nick
            .as_deref()
            .filter(|mushbot| mushbot.eq_ignore_ascii_case(nick))
            .map(|_| self.colours.mushbot as u8)
    }

    pub(crate) fn participants(&self) -> &BTreeMap<String, String> {
        &self.participants
    }

    pub(crate) fn role_label(&self, role: &str) -> Option<&str> {
        is_canonical_ulid(role)
            .then(|| self.participants.get(&format!("role-{role}")))
            .flatten()
            .map(String::as_str)
    }

    /// Exact nicknames take precedence. Labels are useful only when unique.
    pub(crate) fn resolve_participant(&self, name: &str) -> Result<Option<&str>, String> {
        if let Some(nick) = self
            .participants
            .keys()
            .find(|nick| nick.eq_ignore_ascii_case(name))
        {
            return Ok(Some(nick));
        }
        let matches = self
            .participants
            .iter()
            .filter(|(_, label)| label.eq_ignore_ascii_case(name))
            .map(|(nick, _)| nick.as_str())
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [] => Ok(None),
            [nick] => Ok(Some(nick)),
            _ => Err(format!(
                "Ambiguous participant {name:?}. Use a canonical nickname: {}",
                matches.join(", ")
            )),
        }
    }

    // Shared by UI clones; consuming the launch intent survives connection replacement.
    pub(crate) fn take_initial_camp_hint(&self, channel: &ChanNameRef) -> bool {
        let mut pending = self.initial_camp_hint.borrow_mut();
        if pending.as_deref() == Some(channel) {
            pending.take();
            true
        } else {
            false
        }
    }

    // An explicit JOIN retains its usual focus policy. Seeded JOINs consume
    // this preference once, in whichever order the server confirms them.
    pub(crate) fn take_startup_focus(&self, channel: &ChanNameRef) -> Option<bool> {
        self.pending_startup_joins
            .borrow_mut()
            .remove(channel)
            .then(|| self.initial_focus.as_deref() == Some(channel))
    }

    pub(crate) fn channels(&self) -> Vec<ChanName> {
        self.terrain
            .iter()
            .map(|terrain| terrain.channel.clone())
            .collect()
    }

    pub(crate) fn set_channel_label(&self, channel: ChanName, label: String) {
        // The launch snapshot supplies the Expedition's camp alias. Discovery and
        // name resolution supply Tract names, which can differ from that alias.
        if !self
            .terrain
            .iter()
            .any(|entry| entry.channel == channel && entry.kind == TerrainKind::Expedition)
        {
            self.labels.borrow_mut().insert(channel, label);
        }
    }

    pub(crate) fn is_terrain(&self, channel: &ChanNameRef) -> bool {
        // The label table is populated by the Terrain snapshot and validated
        // SledServ replies, never by IRC channel names or topics.
        self.labels.borrow().contains_key(channel)
    }

    pub(crate) fn display_channel(&self, channel: &ChanNameRef) -> String {
        self.labels
            .borrow()
            .get(channel)
            .cloned()
            .unwrap_or_else(|| channel.display().to_owned())
    }
}

pub(crate) fn is_canonical_ulid(value: &str) -> bool {
    value.len() == 26
        && value.as_bytes()[0].is_ascii_digit()
        && value.as_bytes()[0] <= b'7'
        && value.bytes().all(|byte| {
            byte.is_ascii_digit()
                || matches!(byte, b'A'..=b'H' | b'J'..=b'K' | b'M'..=b'N' | b'P'..=b'T' | b'V'..=b'Z')
        })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotWire {
    #[serde(default)]
    initial_camp_hint: Option<String>,
    initial_focus: Option<String>,
    schema_version: u32,
    musher_nick: String,
    mushbot_nick: Option<String>,
    #[serde(default)]
    colours: ParticipantColours,
    #[serde(deserialize_with = "unique_participants")]
    participants: BTreeMap<String, String>,
    terrain: Vec<TerrainWire>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TerrainWire {
    channel: String,
    kind: TerrainKind,
    label: String,
}

fn unique_participants<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    struct Participants;

    impl<'de> Visitor<'de> for Participants {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a mapping from canonical nicknames to participant labels")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut participants = BTreeMap::new();
            while let Some((nick, label)) = map.next_entry::<String, String>()? {
                match participants.entry(nick) {
                    Entry::Vacant(entry) => {
                        entry.insert(label);
                    }
                    Entry::Occupied(entry) => {
                        return Err(A::Error::custom(format!(
                            "duplicate participant nickname {:?}",
                            entry.key()
                        )));
                    }
                }
            }
            Ok(participants)
        }
    }

    deserializer.deserialize_map(Participants)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_focus_applies_to_seeded_joins_once_regardless_of_confirmation_order() {
        let camp = "#01J000000000000000000000C0";
        let trail = "#01J000000000000000000000C1";
        let mut snapshot = serde_json::json!({
            "schema_version": 2,
            "musher_nick": "role-01J000000000000000000000A0",
            "participants": {"role-01J000000000000000000000A0": "operator"},
            "terrain": [
                {"channel": camp, "kind": "expedition", "label": "camp"},
                {"channel": trail, "kind": "trail", "label": "trail"}
            ],
            "initial_focus": camp,
        });
        let session = SledteamSession::parse(&snapshot.to_string()).unwrap();
        assert_eq!(
            session.take_startup_focus(ChanNameRef::new(camp)),
            Some(true)
        );
        assert_eq!(
            session.take_startup_focus(ChanNameRef::new(trail)),
            Some(false)
        );
        assert_eq!(session.take_startup_focus(ChanNameRef::new(trail)), None);
        snapshot["initial_focus"] = serde_json::json!("#01J000000000000000000000C2");
        assert!(SledteamSession::parse(&snapshot.to_string()).is_err());
    }

    #[test]
    fn snapshot_accepts_only_named_bright_colours_and_defaults_missing_fields() {
        let musher = "role-01J000000000000000000000A0";
        let mushbot = "role-01J000000000000000000000A1";
        let mut snapshot = serde_json::json!({
            "schema_version": 2,
            "musher_nick": musher,
            "mushbot_nick": mushbot,
            "participants": {musher: "operator", mushbot: "assistant"},
            "terrain": [],
        });
        let defaults = SledteamSession::parse(&snapshot.to_string()).unwrap();
        assert_eq!(defaults.musher_colour(), 12);
        assert_eq!(defaults.mushbot_colour(mushbot), Some(11));
        for (name, ansi) in [
            ("red", 9),
            ("green", 10),
            ("yellow", 11),
            ("blue", 12),
            ("magenta", 13),
            ("cyan", 14),
        ] {
            snapshot["colours"] = serde_json::json!({"mushbot": name});
            let session = SledteamSession::parse(&snapshot.to_string()).unwrap();
            assert_eq!(session.musher_colour(), 12);
            assert_eq!(session.mushbot_colour(mushbot), Some(ansi));
        }
        snapshot["colours"]["mushbot"] = serde_json::json!("orange");
        assert!(SledteamSession::parse(&snapshot.to_string()).is_err());
    }

    #[test]
    fn integrity_policy_uses_registered_identity_including_explicit_message_targets() {
        use libtiny_client::MultilineError;
        use libtiny_common::MsgSource;
        let session = SledteamSession::default();
        let channel = ChanName::new("#01J00000000000000000000000".into());
        let source = MsgSource::Chan {
            serv: "irc.example".into(),
            chan: channel.clone(),
        };
        assert!(
            session
                .utterance_rejection(&source, MultilineError::Unavailable)
                .is_none()
        );
        session.set_channel_label(channel.clone(), "resolved terrain".into());
        for source in [
            source,
            MsgSource::User {
                serv: "irc.example".into(),
                nick: channel.display().into(),
            },
        ] {
            assert!(
                session
                    .utterance_rejection(&source, MultilineError::Unavailable)
                    .unwrap()
                    .contains("capability is unavailable")
            );
        }
        let query = MsgSource::User {
            serv: "irc.example".into(),
            nick: "ordinary-user".into(),
        };
        assert!(
            session
                .utterance_rejection(&query, MultilineError::Unavailable)
                .is_none()
        );
    }

    #[test]
    fn parses_canonical_channels_labels_and_kinds() {
        let session = SledteamSession::parse(
            r##"{"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"operator"},"terrain":[{"channel":"#01J00000000000000000000000","kind":"expedition","label":"camp"},{"channel":"#01J00000000000000000000001","kind":"trail","label":"Pack sled"},{"channel":"#01J00000000000000000000002","kind":"span","label":"Find rope"}]}"##,
        )
        .unwrap();

        assert_eq!(session.channels().len(), 3);
        assert_eq!(session.terrain[0].kind, TerrainKind::Expedition);
        assert_eq!(session.display_channel(&session.channels()[0]), "camp");
        assert_eq!(session.display_channel(&session.channels()[1]), "Pack sled");
        assert_eq!(session.display_channel(&session.channels()[2]), "Find rope");
    }

    #[test]
    fn distinct_channels_remain_distinct_with_the_same_label() {
        let session = SledteamSession::parse(
            r##"{"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"operator"},"terrain":[{"channel":"#01J00000000000000000000000","kind":"span","label":"build"},{"channel":"#01J00000000000000000000001","kind":"span","label":"build"}]}"##,
        )
        .unwrap();
        let channels = session.channels();

        assert_ne!(channels[0], channels[1]);
        assert_eq!(session.display_channel(&channels[0]), "build");
        assert_eq!(session.display_channel(&channels[1]), "build");
    }

    #[test]
    fn rejects_noncanonical_or_duplicate_channels() {
        assert!(SledteamSession::parse(
            r##"{"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"operator"},"terrain":[{"channel":"#camp","kind":"expedition","label":"camp"}]}"##
        )
        .is_err());
        assert!(SledteamSession::parse(
            r##"{"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"operator"},"terrain":[{"channel":"#01J00000000000000000000000","kind":"trail","label":"one"},{"channel":"#01J00000000000000000000000","kind":"span","label":"two"}]}"##
        )
        .is_err());
    }

    #[test]
    fn runtime_labels_share_the_bootstrap_lookup_and_preserve_fallbacks() {
        let session = SledteamSession::parse(
            r##"{"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"operator"},"terrain":[{"channel":"#01J00000000000000000000000","kind":"expedition","label":"camp"}]}"##,
        )
        .unwrap();
        let runtime_view = session.clone();
        let meter = ChanName::new("#01J00000000000000000000001".to_owned());
        let tract = ChanName::new("#01J00000000000000000000002".to_owned());
        let unknown = ChanName::new("#01J00000000000000000000003".to_owned());
        let wheel = ChanName::new("#01J00000000000000000000004".to_owned());

        runtime_view.set_channel_label(meter.clone(), "meter".to_owned());
        runtime_view.set_channel_label(tract.clone(), "Staging Test Trail".to_owned());
        runtime_view.set_channel_label(wheel.clone(), "wheel".to_owned());

        assert_eq!(session.display_channel(&session.channels()[0]), "camp");
        assert_eq!(session.display_channel(&meter), "meter");
        assert_eq!(session.display_channel(&tract), "Staging Test Trail");
        assert_eq!(session.display_channel(&wheel), "wheel");
        assert_eq!(session.display_channel(&unknown), unknown.display());
        assert_eq!(meter.display(), "#01J00000000000000000000001");
    }
    #[test]
    fn validates_participant_keys_labels_and_the_musher_binding() {
        let valid = r#"{"schema_version":2,"musher_nick":"role-01J000000000000000000000A0","participants":{"role-01J000000000000000000000A0":"Operator"},"terrain":[]}"#;
        assert!(SledteamSession::parse(valid).is_ok());
        for (descriptor, diagnostic) in [
            (
                valid.replace("000A0\":\"Operator", "000a0\":\"Operator"),
                "nickname is not canonical",
            ),
            (valid.replace("Operator", "  "), "has a blank label"),
            (valid.replacen("000A0", "000A1", 1), "musher_nick must name"),
            (
                valid.replace(
                    "\"Operator\"",
                    "\"Operator\",\"role-01J000000000000000000000A0\":\"other\"",
                ),
                "duplicate participant nickname",
            ),
            (
                valid.replace("\"terrain\"", "\"unexpected\""),
                "unknown field",
            ),
        ] {
            let error = SledteamSession::parse(&descriptor).unwrap_err();
            assert!(error.contains(diagnostic), "{error}");
        }
    }
}
