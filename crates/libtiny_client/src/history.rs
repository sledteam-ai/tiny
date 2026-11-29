//! Correlate LATEST replies and keep playback out of the live IRC state machine.

use std::collections::HashMap;
use std::future::pending;
use std::time::Duration;

use libtiny_common::{ChanName, ChanNameRef};
use libtiny_wire::{Cmd, Msg, MsgTarget};
use tokio::time::{Instant, sleep_until};

use crate::{Event, multiline};

const PAGE_SIZE: usize = 20;
const TIMEOUT: Duration = Duration::from_secs(10);
// Bound partial pages independently of the server's frame and byte budgets.
const MAX_FRAMES: usize = 2048;
const MAX_PAGE_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub struct HistoryPage {
    pub channel: ChanName,
    pub request: u64,
    pub exhausted: bool,
    pub messages: Vec<Msg>,
}

struct Request {
    id: u64,
    deadline: Option<Instant>,
    opened: bool,
}

struct Page {
    channel: ChanName,
    request: Option<u64>,
    exhausted: bool,
    frames: usize,
    bytes: usize,
    entries: Vec<Option<Msg>>,
    multiline: multiline::Reassembler,
}

struct Child {
    parent: String,
    slot: Option<usize>,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct History {
    requests: HashMap<ChanName, Request>,
    pages: HashMap<String, Page>,
    children: HashMap<String, Child>,
}

impl History {
    pub(crate) fn start(&mut self, channel: ChanName, request: u64) -> Option<String> {
        if self.requests.contains_key(&channel) {
            return None;
        }
        let command = format!("CHATHISTORY LATEST {} * {PAGE_SIZE}\r\n", channel.display());
        self.requests.insert(
            channel,
            Request {
                id: request,
                deadline: Some(Instant::now() + TIMEOUT),
                opened: false,
            },
        );
        Some(command)
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.requests
            .values()
            .filter_map(|request| request.deadline)
            .min()
    }

    pub(crate) fn expire(&mut self) {
        let now = Instant::now();
        for request in self.requests.values_mut() {
            if request.deadline.is_some_and(|deadline| now >= deadline) {
                // Keep the association until the late reply closes so it cannot
                // be mistaken for a new request for this target.
                request.deadline = None;
            }
        }
        for page in self.pages.values_mut() {
            if self
                .requests
                .get(&page.channel)
                .is_some_and(|request| request.deadline.is_none())
            {
                page.discard();
            }
        }
    }

    pub(crate) fn is_playback(&self, reference: &str) -> bool {
        self.pages.contains_key(reference) || self.children.contains_key(reference)
    }

    pub(crate) fn invalidate(&mut self, reference: &str) {
        let outer = self
            .children
            .get(reference)
            .map_or(reference, |child| child.parent.as_str());
        if let Some(page) = self.pages.get_mut(outer) {
            page.discard();
        }
    }

    pub(crate) fn route(&mut self, msg: Msg, bytes: usize) -> Option<Event> {
        let parent = msg.tag_value("batch");

        if let Cmd::BATCH {
            reference,
            batch_type,
            params,
        } = &msg.cmd
        {
            match batch_type.as_deref() {
                Some("chathistory") if parent.is_none() => {
                    let channel = ChanName::new(params.first().cloned().unwrap_or_default());
                    let request = self.requests.get_mut(&channel).and_then(|request| {
                        if params.len() != 1 {
                            return None;
                        }
                        if request.opened {
                            return None;
                        }
                        request.opened = true;
                        Some(request.id)
                    });
                    let mut page = Page {
                        channel,
                        request,
                        exhausted: msg.tag("draft/chathistory-end").is_some(),
                        frames: 0,
                        bytes: 0,
                        entries: Vec::new(),
                        multiline: Default::default(),
                    };
                    if let Some(previous) = self.pages.remove(reference) {
                        self.release_request(&previous);
                        page.discard();
                    }
                    self.pages.insert(reference.clone(), page);
                    return None;
                }
                None if self.pages.contains_key(reference) => {
                    let page = self.pages.remove(reference).unwrap();
                    self.children
                        .retain(|_, child| child.parent != *reference || !child.closed);
                    let request = self.release_request(&page)?;
                    if page.frames >= MAX_FRAMES
                        || parent.is_some()
                        || request
                            .deadline
                            .is_none_or(|deadline| Instant::now() >= deadline)
                    {
                        return None;
                    }
                    return Some(Event::History(HistoryPage {
                        channel: page.channel,
                        request: request.id,
                        exhausted: page.exhausted,
                        messages: page.entries.into_iter().collect::<Option<Vec<_>>>()?,
                    }));
                }
                None if self.children.contains_key(reference) => {
                    let child = self.children.get_mut(reference).unwrap();
                    if child.closed {
                        return None;
                    }
                    child.closed = true;
                    if !self.pages.contains_key(&child.parent) {
                        self.children.remove(reference);
                        return None;
                    }
                    if let Some(page) = self.pages.get_mut(&child.parent)
                        && let Some(slot) = child.slot.filter(|_| page.record_frame(bytes))
                    {
                        // Vocal tags both nested delimiters with their parent.
                        if parent == Some(&child.parent)
                            && let multiline::Output::Multiline(message) =
                                page.multiline.process(msg)
                        {
                            page.entries[slot] = Some(message);
                        } else {
                            page.discard();
                        }
                    }
                    return None;
                }
                Some(_) if parent.is_some_and(|parent| self.is_playback(parent)) => {
                    let parent = parent.unwrap();
                    let outer = self
                        .children
                        .get(parent)
                        .map_or(parent, |child| child.parent.as_str());
                    let available = !self.children.contains_key(reference)
                        && !self.pages.contains_key(reference);
                    let mut slot = None;
                    if let Some(page) = self.pages.get_mut(outer)
                        && page.record_frame(bytes)
                    {
                        if parent == outer
                            && batch_type.as_deref() == Some("draft/multiline")
                            && params.len() == 1
                            && ChanNameRef::new(&params[0]) == page.channel.as_ref()
                            && available
                        {
                            slot = Some(page.entries.len());
                            page.entries.push(None);
                        } else {
                            page.discard();
                        }
                    }
                    let outer = outer.to_owned();
                    self.children.insert(
                        reference.clone(),
                        Child {
                            parent: outer.clone(),
                            slot,
                            closed: false,
                        },
                    );
                    if slot.is_some() {
                        self.pages.get_mut(&outer).unwrap().multiline.process(msg);
                    }
                    return None;
                }
                _ => {}
            }
        }

        if let Some(parent) = parent {
            if let Some(child) = self.children.get(parent) {
                if let Some(page) = self.pages.get_mut(&child.parent)
                    && child.slot.is_some()
                    && page.record_frame(bytes)
                    && (child.closed
                        || !matches!(
                            msg.cmd,
                            Cmd::PRIVMSG {
                                is_notice: false,
                                ..
                            }
                        )
                        || !matches!(page.multiline.process(msg), multiline::Output::Pending))
                {
                    page.discard();
                }
                return None;
            }
            if let Some(page) = self.pages.get_mut(parent) {
                if page.record_frame(bytes)
                    && let Cmd::PRIVMSG {
                        target: MsgTarget::Chan(target),
                        is_notice: false,
                        ..
                    } = &msg.cmd
                {
                    if target == &page.channel {
                        page.entries.push(Some(msg));
                    } else {
                        page.discard();
                    }
                }
                return None;
            }
        }

        if let Cmd::Other { cmd, params } = &msg.cmd
            && cmd == "FAIL"
            && params
                .first()
                .is_some_and(|command| command == "CHATHISTORY")
        {
            if let [_, _, subcommand, channel, ..] = params.as_slice()
                && subcommand == "LATEST"
                && let Some(request) = self.requests.remove(ChanNameRef::new(channel))
            {
                for page in self
                    .pages
                    .values_mut()
                    .filter(|page| page.request == Some(request.id))
                {
                    page.discard();
                }
            }
            return None;
        }

        Some(Event::Msg(msg))
    }

    fn release_request(&mut self, page: &Page) -> Option<Request> {
        let request = self.requests.get(&page.channel)?;
        (page.request == Some(request.id)).then(|| self.requests.remove(&page.channel).unwrap())
    }
}

impl Page {
    fn discard(&mut self) {
        self.frames = MAX_FRAMES;
        self.entries.clear();
        self.multiline = Default::default();
    }

    fn record_frame(&mut self, bytes: usize) -> bool {
        if self.request.is_none() || self.frames >= MAX_FRAMES {
            return false;
        }
        self.frames += 1;
        self.bytes += bytes;
        if self.bytes > MAX_PAGE_BYTES {
            self.discard();
            return false;
        }
        true
    }
}

pub(crate) async fn wait_for_deadline(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        sleep_until(deadline).await;
    } else {
        pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libtiny_wire::parse_irc_msg_with_playback;

    fn feed(history: &mut History, line: &str) -> Option<Event> {
        let mut bytes = format!("{line}\r\n").into_bytes();
        let len = bytes.len();
        let msg =
            parse_irc_msg_with_playback(&mut bytes, |reference| history.is_playback(reference))
                .unwrap()
                .unwrap();
        history.route(msg, len)
    }

    #[test]
    fn expired_history_stays_quarantined_and_empty_end_marker_is_preserved() {
        let mut history = History::default();
        let channel = ChanName::new("#terrain".into());
        history.start(channel.clone(), 1).unwrap();
        assert!(feed(&mut history, ":server BATCH +old chathistory #terrain").is_none());
        assert!(feed(&mut history, "@batch=old :a!u@h PRIVMSG #terrain :partial").is_none());
        history.requests.get_mut(&channel).unwrap().deadline = Some(Instant::now());
        history.expire();
        assert!(history.pages["old"].entries.is_empty());
        assert!(feed(&mut history, "@batch=old :a!u@h PRIVMSG #terrain :late").is_none());
        assert!(matches!(
            feed(&mut history, ":a!u@h PRIVMSG #terrain :live"),
            Some(Event::Msg(_))
        ));
        assert!(feed(&mut history, ":server BATCH -old").is_none());

        history.start(channel.clone(), 2).unwrap();
        assert!(
            feed(
                &mut history,
                "@draft/chathistory-end :server BATCH +empty chathistory #terrain"
            )
            .is_none()
        );
        let Some(Event::History(page)) = feed(&mut history, ":server BATCH -empty") else {
            panic!("expected completed empty history page");
        };
        assert_eq!(page.channel, channel);
        assert_eq!(page.request, 2);
        assert!(page.exhausted);
        assert!(page.messages.is_empty());
    }

    #[test]
    fn nested_playback_restores_raw_body_and_opener_metadata_in_page_order() {
        let mut history = History::default();
        history.start(ChanName::new("#terrain".into()), 1).unwrap();
        for line in [
            ":server BATCH +page chathistory #terrain",
            "@batch=page;msgid=abc;time=2024-01-01T00:00:00.123Z;sledteam/role-name=old\\sname :a!u@h BATCH +nested draft/multiline #terrain",
            "@batch=nested :a!u@h PRIVMSG #terrain :\x01ACTION literal\x01",
            "@batch=page :b!u@h PRIVMSG #terrain :following",
            "@batch=nested;draft/multiline-concat :a!u@h PRIVMSG #terrain :  ",
            "@batch=nested :a!u@h PRIVMSG #terrain :",
            "@batch=nested :a!u@h PRIVMSG #terrain :雪",
            "@batch=nested :a!u@h PRIVMSG #terrain :",
            "@batch=page :server BATCH -nested",
        ] {
            assert!(feed(&mut history, line).is_none(), "{line}");
        }
        let Some(Event::History(page)) = feed(&mut history, ":server BATCH -page") else {
            panic!("expected completed history page");
        };
        assert_eq!(page.messages.len(), 2);
        let first = &page.messages[0];
        assert_eq!(first.tag_value("msgid"), Some("abc"));
        assert_eq!(first.tag_value("time"), Some("2024-01-01T00:00:00.123Z"));
        assert_eq!(first.tag_value("sledteam/role-name"), Some("old name"));
        assert!(matches!(&first.cmd, Cmd::PRIVMSG { msg, ctcp: None, .. }
            if msg == "\x01ACTION literal\x01  \n\n雪\n"));
        assert!(matches!(&page.messages[1].cmd, Cmd::PRIVMSG { msg, .. } if msg == "following"));
    }
}
