//! Transient first-run arrival, armed only after the camp's first paint.
use crate::{conn::Client, ui::UI};
use libtiny_common::{ChanName, MsgSource};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

pub(crate) const CAMP_ARRIVAL_INTERVAL: Duration = Duration::from_millis(1000);

#[derive(Clone, Default)]
pub(crate) struct Arrival(Rc<RefCell<Option<Reservation>>>);

#[derive(Clone)]
struct Reservation {
    source: MsgSource,
    focus_revision: Option<u64>,
    active: Rc<Cell<bool>>,
}

pub(crate) struct PendingArrival {
    pub(crate) deadline: tokio::time::Instant,
    reservation: Reservation,
}

impl Arrival {
    pub(crate) fn schedule(
        &self,
        ui: &UI,
        serv: &str,
        channel: ChanName,
    ) -> Option<PendingArrival> {
        self.cancel();
        let source = MsgSource::Chan {
            serv: serv.to_owned(),
            chan: channel,
        };
        if !eligible(ui, &source) {
            return None;
        }
        let active = Rc::new(Cell::new(true));
        let reservation = Reservation {
            source,
            focus_revision: ui.focus_revision(),
            active,
        };
        *self.0.borrow_mut() = Some(reservation.clone());
        Some(PendingArrival {
            deadline: tokio::time::Instant::now() + CAMP_ARRIVAL_INTERVAL,
            reservation,
        })
    }

    pub(crate) fn cancel(&self) {
        if let Some(reservation) = self.0.borrow_mut().take() {
            reservation.active.set(false);
        }
    }

    // Every input and connection update draws, so leaving and returning before the
    // deadline still cancels delivery. A later focus change never re-arms intent.
    pub(crate) fn observe(&self, ui: &UI) {
        let invalid = self.0.borrow().as_ref().is_some_and(|reservation| {
            !eligible(ui, &reservation.source) || reservation.focus_revision != ui.focus_revision()
        });
        if invalid {
            self.cancel();
        }
    }
}

fn eligible(ui: &UI, source: &MsgSource) -> bool {
    match source {
        MsgSource::Chan { serv, chan } => {
            ui.current_tab().as_ref() == Some(source) && ui.joins.is_joined(serv, chan)
        }
        _ => false,
    }
}

impl PendingArrival {
    pub(crate) fn deliver(self, ui: &UI, client: &dyn Client) {
        if self.reservation.active.replace(false)
            && eligible(ui, &self.reservation.source)
            && self.reservation.focus_revision == ui.focus_revision()
        {
            crate::cmd::sledteam::send_request(
                ui,
                client,
                self.reservation.source.clone(),
                "hint",
                false,
            );
        }
    }
}

impl Drop for PendingArrival {
    fn drop(&mut self) {
        self.reservation.active.set(false);
    }
}

pub(crate) fn own_join_channel(
    event: &libtiny_client::Event,
    client: &dyn Client,
) -> Option<ChanName> {
    use libtiny_wire::{Cmd, Pfx};
    if let libtiny_client::Event::Msg(msg) = event {
        if let Cmd::JOIN { chan } = &msg.cmd {
            if matches!(&msg.pfx, Some(Pfx::User { nick, .. }) | Some(Pfx::Ambiguous(nick))
                if nick == &client.get_nick())
            {
                return Some(chan.clone());
            }
        }
    }
    None
}
