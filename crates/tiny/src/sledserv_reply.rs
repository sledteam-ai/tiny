/// Apply only continuations already validated and consumed by exact request ID.
pub(crate) fn apply_reply(
    client: &dyn crate::conn::Client,
    ui: &crate::ui::UI,
    serv: &str,
    reply: crate::ui::SledservReply,
) {
    use crate::ui::SledservReply;
    let (ulid, label, background) = match reply {
        SledservReply::Join { ulid, label } => (ulid, label, false),
        SledservReply::BackgroundJoin { ulid, label } => (ulid, label, true),
        SledservReply::HikeJoin(join) => return join.apply(ui, client),
        SledservReply::Displayed => return,
    };
    if crate::sledteam_session::is_canonical_ulid(&ulid) {
        ui.set_sledteam_channel_label(serv, &ulid, label);
        if background {
            crate::joins::join_background(client, ui, &ulid);
        } else {
            crate::cmd::join_canonical(client, ui, serv, &ulid);
        }
    } else {
        ui.show_command_feedback(
            &["SledServ returned an invalid channel ULID.".to_owned()],
            &libtiny_common::MsgTarget::Server { serv },
        );
    }
}

/// Bound pending replies to the same connection task token as JOIN intents.
/// A retiring task must not clear requests registered for its replacement.
pub(crate) struct ConnectionLifetime<'a> {
    ui: &'a crate::ui::UI,
    connection: crate::joins::ConnectionLifetime<'a>,
    serv: &'a str,
}
impl<'a> ConnectionLifetime<'a> {
    pub(crate) fn begin(ui: &'a crate::ui::UI, serv: &'a str) -> Self {
        ui.clear_sledserv_hikes(serv);
        Self {
            ui,
            connection: crate::joins::ConnectionLifetime::begin(&ui.joins, serv),
            serv,
        }
    }
    pub(crate) fn is_current(&self) -> bool {
        self.connection.is_current()
    }
}
impl Drop for ConnectionLifetime<'_> {
    fn drop(&mut self) {
        if self.is_current() {
            self.ui.clear_sledserv_requests(self.serv);
        }
    }
}
