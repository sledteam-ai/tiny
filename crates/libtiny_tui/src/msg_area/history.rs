use std::collections::{HashSet, VecDeque};

use super::{Line, MsgArea};

impl MsgArea {
    pub(crate) fn has_message(&self, id: &str) -> bool {
        self.message_counts.contains_key(id)
    }

    pub(crate) fn history_staging_area(&self) -> Self {
        Self::new(self.width, self.height, usize::MAX, self.layout)
    }

    pub(crate) fn merge_history(&mut self, mut page: Self) {
        // Keep the newest whole utterances that fit. Count replaced live rows
        // against the same budget so trimming history cannot lose live output.
        let mut room = self.scrollback.saturating_sub(self.lines.len());
        let mut kept = page.lines.len();
        while kept > 0 {
            let id = message_id(&page.lines[kept - 1]).unwrap();
            let start = page
                .lines
                .range(..kept)
                .rposition(|line| message_id(line) != Some(id))
                .map_or(0, |index| index + 1);
            let available = room.saturating_add(self.message_counts.get(id).copied().unwrap_or(0));
            let size = kept - start;
            if size > available {
                break;
            }
            room = available - size;
            kept = start;
        }
        page.lines.drain(..kept);

        let returned_ids: HashSet<_> = page
            .lines
            .iter()
            .filter_map(|line| line.identity.as_ref().map(|identity| identity.id.clone()))
            .collect();
        let replacing = |line: &Line| message_id(line).is_some_and(|id| returned_ids.contains(id));
        let width = self.width;
        // A zero offset follows the tail. While browsing, keep a surviving
        // visible row anchored even if the merge changes wrapped rows below it.
        let anchor = if self.scroll == 0 {
            None
        } else {
            let mut below = self.scroll;
            self.lines
                .iter_mut()
                .enumerate()
                .rev()
                .find_map(|(index, line)| {
                    let height = line.rendered_height(width);
                    let anchor = (below < height && !replacing(line)).then_some((index, below));
                    below -= height;
                    anchor
                })
        };

        let mut merged = VecDeque::with_capacity(self.lines.len() + page.lines.len());
        // Merge from the tail. A tie keeps the server page ahead of existing live
        // rows, and preserves the server's ordering within the page.
        for (index, line) in self.lines.drain(..).enumerate().rev() {
            if replacing(&line) {
                continue;
            }
            if let Some(live) = &line.identity {
                while page.lines.back().is_some_and(|line| {
                    line.identity
                        .as_ref()
                        .is_some_and(|history| history.time > live.time)
                }) {
                    merged.push_front(page.lines.pop_back().unwrap());
                }
            }
            if let Some((anchor_index, row_offset)) = anchor
                && anchor_index == index
            {
                let rows_below: i32 = merged
                    .iter_mut()
                    .map(|line| line.rendered_height(width))
                    .sum();
                self.scroll = (rows_below + row_offset).max(0);
            }
            merged.push_front(line);
        }
        page.lines.append(&mut merged);
        self.lines = page.lines;
        let mut height = 0;
        self.message_counts.clear();
        for line in &mut self.lines {
            height += line.rendered_height(width);
            if let Some(identity) = &line.identity {
                *self.message_counts.entry(identity.id.clone()).or_default() += 1;
            }
        }
        self.lines_height = Some(height);
        self.scroll = self.scroll.min((height - self.height).max(0));
    }
}

fn message_id(line: &Line) -> Option<&str> {
    line.identity.as_ref().map(|identity| identity.id.as_ref())
}
