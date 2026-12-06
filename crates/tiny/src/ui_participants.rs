//! Resolve managed participant labels without changing wire addresses.

use super::UI;

impl UI {
    pub(crate) fn bind_managed_server(&mut self, serv: &str) {
        self.managed_server = Some(serv.to_owned());
        self.set_managed_participant_labels(serv, None);
    }

    fn set_managed_participant_labels(&self, serv: &str, nick: Option<&str>) {
        let mut labels = self.sledteam_session.participants().clone();
        if let Some(label) = labels.remove(self.sledteam_session.musher_nick())
            && let Some(nick) = nick
        {
            labels.insert(nick.to_owned(), label);
        }
        self.ui
            .set_participant_labels(serv, &labels, self.sledteam_session.musher_colour());
    }

    pub(crate) fn set_nick(&self, serv: &str, nick: &str) {
        if self.is_managed_server(serv) {
            self.set_managed_participant_labels(serv, Some(nick));
        }
        self.ui.set_nick(serv, nick);
    }

    pub(crate) fn musher_label(&self, serv: &str) -> Option<&str> {
        self.is_managed_server(serv)
            .then(|| {
                self.sledteam_session
                    .participants()
                    .get(self.sledteam_session.musher_nick())
            })
            .flatten()
            .map(String::as_str)
    }

    pub(crate) fn conversation_label<'a>(
        &'a self,
        serv: &str,
        sender: &'a str,
        role: Option<&str>,
        own: bool,
    ) -> &'a str {
        if self.is_managed_server(serv) {
            if let Some(role) = role {
                return self.sledteam_session.role_label(role).unwrap_or(sender);
            }
            if own {
                return self.musher_label(serv).unwrap_or(sender);
            }
        }
        self.participant_name(serv, sender)
    }

    pub(crate) fn speaker_color(
        &self,
        serv: &str,
        sender: &str,
        role: Option<&str>,
        own: bool,
    ) -> Option<u8> {
        if !self.is_managed_server(serv) {
            return None;
        }
        let role_key = role.map(|role| format!("role-{role}"));
        let key = role_key.as_deref().unwrap_or(sender);
        let musher = self.sledteam_session.musher_nick();
        if (role.is_none() && own) || key.eq_ignore_ascii_case(musher) {
            Some(self.sledteam_session.musher_colour())
        } else if let Some(colour) = self.sledteam_session.mushbot_colour(key) {
            Some(colour)
        } else if self
            .sledteam_session
            .participants()
            .keys()
            .any(|nick| nick.eq_ignore_ascii_case(key))
        {
            Some(11) // ANSI bright yellow
        } else {
            None
        }
    }

    pub(crate) fn historical_musher_label(&self, serv: &str, role_key: &str) -> Option<&str> {
        (role_key == self.sledteam_session.musher_nick())
            .then(|| self.musher_label(serv))
            .flatten()
    }

    pub(crate) fn participant_name<'a>(&'a self, serv: &str, nick: &'a str) -> &'a str {
        if self.is_managed_server(serv)
            && let Some((_, label)) =
                self.sledteam_session
                    .participants()
                    .iter()
                    .find(|(key, _)| {
                        key.as_str() != self.sledteam_session.musher_nick()
                            && key.eq_ignore_ascii_case(nick)
                    })
        {
            return label;
        }
        nick
    }

    pub(crate) fn resolve_participant<'a>(
        &'a self,
        serv: &str,
        name: &str,
        own_nick: &'a str,
    ) -> Result<Option<&'a str>, String> {
        if self.is_managed_server(serv) {
            self.sledteam_session
                .resolve_participant(name)
                .map(|resolved| {
                    resolved.map(|key| {
                        if key == self.sledteam_session.musher_nick() {
                            own_nick
                        } else {
                            key
                        }
                    })
                })
        } else {
            Ok(None)
        }
    }
}
