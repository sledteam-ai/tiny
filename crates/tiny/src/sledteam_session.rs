//! Sledteam launch-session presentation and conversational integrity policy.
//!
//! The snapshot is a one-shot input from Sled. Canonical IRC channel names
//! remain the keys; terrain kinds and labels exist only for presentation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use libtiny_common::{ChanName, ChanNameRef};
use serde::Deserialize;

const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Default)]
pub(crate) struct SledteamSession {
    terrain: Vec<TerrainChannel>,
    initial_camp_hint: Rc<RefCell<Option<ChanName>>>,
    labels: Rc<RefCell<HashMap<ChanName, String>>>,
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
        if !self.labels.borrow().contains_key(chan) {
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
        let snapshot: SnapshotWire = serde_yaml::from_str(json)
            .map_err(|error| format!("invalid Sledteam session snapshot: {error}"))?;
        if snapshot.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "unsupported Sledteam session schema_version {}; expected {SCHEMA_VERSION}",
                snapshot.schema_version
            ));
        }

        let mut session = Self::default();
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
        Ok(session)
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

    pub(crate) fn channels(&self) -> Vec<ChanName> {
        self.terrain
            .iter()
            .map(|terrain| terrain.channel.clone())
            .collect()
    }

    pub(crate) fn set_channel_label(&self, channel: ChanName, label: String) {
        self.labels.borrow_mut().insert(channel, label);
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
    schema_version: u32,
    terrain: Vec<TerrainWire>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TerrainWire {
    channel: String,
    kind: TerrainKind,
    label: String,
}

#[cfg(test)]
mod tests {
    use super::*;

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
            r##"{"schema_version":1,"terrain":[{"channel":"#01J00000000000000000000000","kind":"expedition","label":"camp"},{"channel":"#01J00000000000000000000001","kind":"trail","label":"Pack sled"},{"channel":"#01J00000000000000000000002","kind":"span","label":"Find rope"}]}"##,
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
            r##"{"schema_version":1,"terrain":[{"channel":"#01J00000000000000000000000","kind":"span","label":"build"},{"channel":"#01J00000000000000000000001","kind":"span","label":"build"}]}"##,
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
            r##"{"schema_version":1,"terrain":[{"channel":"#camp","kind":"expedition","label":"camp"}]}"##
        )
        .is_err());
        assert!(SledteamSession::parse(
            r##"{"schema_version":1,"terrain":[{"channel":"#01J00000000000000000000000","kind":"trail","label":"one"},{"channel":"#01J00000000000000000000000","kind":"span","label":"two"}]}"##
        )
        .is_err());
    }

    #[test]
    fn runtime_labels_share_the_bootstrap_lookup_and_preserve_fallbacks() {
        let session = SledteamSession::parse(
            r##"{"schema_version":1,"terrain":[{"channel":"#01J00000000000000000000000","kind":"expedition","label":"camp"}]}"##,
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
}
