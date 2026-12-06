use super::{SASLAuth, Sender, StateInner, wire};

#[derive(Clone, Copy)]
pub(crate) struct Registration {
    pub nickname: fn() -> String,
    pub required_capabilities: &'static [&'static str],
}

#[derive(Default)]
pub(super) struct HistoryCaps {
    message_tags: bool,
    server_time: bool,
    chathistory: bool,
}

impl HistoryCaps {
    pub(super) fn ready(&self) -> bool {
        self.message_tags && self.server_time && self.chathistory
    }

    fn set(&mut self, name: &str, enabled: bool) {
        match name {
            "message-tags" => self.message_tags = enabled,
            "server-time" => self.server_time = enabled,
            "draft/chathistory" => self.chathistory = enabled,
            _ => {}
        }
    }
}

impl StateInner {
    pub(super) fn registration_error(&self, msg: &wire::Msg) -> Option<String> {
        let required = self.registration?.required_capabilities;
        if self.nick_accepted {
            return None;
        }
        match &msg.cmd {
            wire::Cmd::CAP {
                subcommand,
                continuation,
                params,
                ..
            } => match subcommand.as_str() {
                "LS" if !continuation => required
                    .iter()
                    .find(|name| {
                        !self
                            .cap_ls
                            .iter()
                            .chain(params)
                            .any(|cap| cap_name(cap) == **name)
                    })
                    .map(|name| {
                        format!("Server does not advertise required IRC capability {name}.")
                    }),
                "ACK" if self.introduced => required
                    .iter()
                    .find(|name| !params.iter().any(|cap| cap == **name))
                    .map(|name| {
                        format!("Server did not acknowledge required IRC capability {name}.")
                    }),
                "NAK" => Some(format!(
                    "Server refused IRC registration capabilities (required: {}).",
                    required.join(", ")
                )),
                _ => None,
            },
            wire::Cmd::Reply { num: 421, params }
                if params
                    .get(1)
                    .is_some_and(|command| command.eq_ignore_ascii_case("CAP")) =>
            {
                Some("Server does not support IRC capability negotiation.".into())
            }
            wire::Cmd::Reply { num: 1, params } => {
                if !self.required_acknowledged {
                    Some("Server completed IRC registration without acknowledging the required capabilities.".into())
                } else if params.first() != Some(&self.current_nick) {
                    Some(format!(
                        "Server did not register the requested IRC nickname {}.",
                        self.current_nick
                    ))
                } else {
                    None
                }
            }
            wire::Cmd::Reply { num: 432, .. } => Some(format!(
                "Server rejected IRC nickname {}.",
                self.current_nick
            )),
            _ => None,
        }
    }

    pub(super) fn handle_cap(
        &mut self,
        subcommand: &str,
        continuation: bool,
        params: &[String],
        snd_irc_msg: &mut Sender<String>,
    ) {
        if matches!(subcommand, "ACK" | "NAK" | "DEL") {
            for cap in params {
                let enabled = subcommand == "ACK" && !cap.starts_with('-');
                let name = cap_name(cap);
                match name {
                    "batch" => self.batch_negotiated = enabled,
                    "echo-message" => self.echo_message = enabled,
                    "draft/multiline" => self.multiline_negotiated = enabled,
                    _ => self.history_caps.set(name, enabled),
                }
            }
        }
        match subcommand {
            "ACK" => {
                if self.registration.is_some() {
                    if !self.introduced {
                        return;
                    }
                    self.required_acknowledged = true;
                }
                if params.iter().any(|cap| cap_name(cap) == "sasl") {
                    if let Some(sasl) = &self.server_info.sasl_auth {
                        let msg = match sasl {
                            SASLAuth::Plain { .. } => "PLAIN",
                            SASLAuth::External { .. } => "EXTERNAL",
                        };
                        snd_irc_msg.try_send(wire::authenticate(msg)).unwrap();
                    } else {
                        warn!("SASL AUTH not set but got SASL ACK");
                        snd_irc_msg.try_send(wire::cap_end()).unwrap();
                    }
                } else {
                    snd_irc_msg.try_send(wire::cap_end()).unwrap();
                }
            }
            "NAK" => snd_irc_msg.try_send(wire::cap_end()).unwrap(),
            "LS" => {
                self.cap_ls.extend(params.iter().cloned());
                if continuation {
                    return;
                }

                self.introduce(snd_irc_msg);
                self.advertised_multiline_limits = self
                    .cap_ls
                    .iter()
                    .find_map(|cap| parse_multiline_limits(cap));

                let has_cap = |name| self.cap_ls.iter().any(|cap| cap_name(cap) == name);
                let mut requested = Vec::new();
                if has_cap("batch") {
                    requested.push("batch");
                }
                if self.advertised_multiline_limits.is_some() {
                    requested.push("draft/multiline");
                }
                if self.advertised_multiline_limits.is_some()
                    && has_cap("batch")
                    && ["message-tags", "server-time", "draft/chathistory"]
                        .into_iter()
                        .all(has_cap)
                {
                    requested.extend(["server-time", "draft/chathistory"]);
                }
                for cap in ["message-tags", "echo-message"] {
                    if has_cap(cap) {
                        requested.push(cap);
                    }
                }
                if self.server_info.sasl_auth.is_some() && has_cap("sasl") {
                    requested.push("sasl");
                }
                if let Some(registration) = self.registration {
                    for name in registration.required_capabilities {
                        if !requested.contains(name) {
                            requested.push(name);
                        }
                    }
                }

                if requested.is_empty() {
                    snd_irc_msg.try_send(wire::cap_end()).unwrap();
                } else {
                    snd_irc_msg.try_send(wire::cap_req(&requested)).unwrap();
                }
            }
            _ => {}
        }
    }
}

fn cap_name(cap: &str) -> &str {
    cap.trim_start_matches(['-', '~', '='])
        .split_once('=')
        .map_or(cap.trim_start_matches(['-', '~', '=']), |(name, _)| name)
}

fn parse_multiline_limits(cap: &str) -> Option<(usize, usize)> {
    let value = cap.strip_prefix("draft/multiline=")?;
    let mut max_bytes = None;
    let mut max_lines = usize::MAX;
    for token in value.split(',') {
        if let Some(value) = token.strip_prefix("max-bytes=") {
            max_bytes = value.parse::<usize>().ok().filter(|limit| *limit > 0);
        } else if let Some(value) = token.strip_prefix("max-lines=") {
            max_lines = value.parse::<usize>().ok().filter(|limit| *limit > 0)?;
        }
    }
    Some((max_bytes?, max_lines))
}
