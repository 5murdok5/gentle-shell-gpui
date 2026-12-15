//! A bounded projection of the host's immutable history. Paging never replays
//! events, seeds the prompt picker or changes the live agent's context.
use std::collections::{HashSet, VecDeque};

use gentle_core::transcript::{Item, Transcript};
use gpui_kit::{Context, SharedString};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{SessionView, state::Link};
use crate::shared::language;

const WINDOW: usize = 3;
const PAGE_SIZE: usize = 50;

#[derive(Clone, Deserialize)]
struct Bounds {
    generation: String,
    total: u64,
    start: u64,
    before: Option<String>,
    after: Option<String>,
}

#[derive(Clone)]
struct Fragment {
    reference: String,
    bytes: u64,
    limit: u64,
    last: Option<u64>,
    start: Option<u64>,
    images: Vec<Value>,
    previous: Option<u64>,
    next: Option<u64>,
}

#[derive(Clone)]
pub(super) struct Page {
    bounds: Bounds,
    messages: Vec<Value>,
    fragment: Option<Box<Fragment>>,
}

impl Page {
    pub(super) fn parse(data: &Value) -> Option<Self> {
        let bounds: Bounds = serde_json::from_value(data["historyPage"].clone()).ok()?;
        let messages = data["messages"].as_array()?;
        let end = bounds.start.checked_add(messages.len() as u64)?;
        if !(1..=PAGE_SIZE).contains(&messages.len())
            || end > bounds.total
            || bounds.generation.is_empty()
            || bounds.before.is_some() != (bounds.start > 0)
            || bounds.after.is_some() != (end < bounds.total)
        {
            return None;
        }
        let fragment = if let [message] = messages.as_slice()
            && let Some(bytes) = message["historyBytes"].as_u64()
            && let Some(reference) = message["historyRef"].as_str()
        {
            let last = message["historyLast"].as_u64();
            let tail = message["historyImageTail"].as_u64().unwrap_or(0);
            let limit = bytes.checked_add(tail)?;
            if last.is_some_and(|offset| offset >= limit) || (tail > 0 && last != Some(limit - 1)) {
                return None;
            }
            let images = message["historyImages"]
                .as_array()
                .into_iter()
                .flatten()
                // The transcript parser handles both inline data and host references.
                .filter(|block| block["type"] == "image")
                .cloned()
                .collect();
            Some(Box::new(Fragment {
                reference: reference.to_owned(),
                bytes,
                limit,
                last,
                start: None,
                images,
                previous: None,
                next: None,
            }))
        } else {
            None
        };
        Some(Self {
            bounds,
            messages: messages.clone(),
            fragment,
        })
    }

    fn end(&self) -> u64 {
        self.bounds.start + self.messages.len() as u64
    }

    fn adjacent(&self, other: &Self, side: Side) -> bool {
        self.bounds.generation == other.bounds.generation
            && self.bounds.total == other.bounds.total
            && match side {
                Side::Before => other.end() == self.bounds.start,
                Side::After => other.bounds.start == self.end(),
                Side::Initial => false,
            }
    }

    fn request(&self, side: Side) -> Option<Fetch> {
        if let Some(fragment) = &self.fragment {
            let offset = match side {
                Side::Initial => Some(fragment.last.unwrap_or(0)),
                Side::Before => fragment.previous,
                Side::After => fragment.next,
            };
            if let Some(offset) = offset {
                return Some(Fetch::Chunk(self.clone(), offset));
            }
        }
        let cursor = match side {
            Side::Before => &self.bounds.before,
            Side::After => &self.bounds.after,
            Side::Initial => return None,
        };
        cursor.clone().map(Fetch::Page)
    }

    fn fill(mut self, data: &Value, offset: u64) -> Option<Self> {
        let text = data["text"].as_str()?;
        let fragment = self.fragment.as_mut()?;
        fragment.previous = data["previous"].as_u64();
        fragment.next = data["next"].as_u64();
        let images = data["historyImages"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        if images.len() > 64
            || images
                .iter()
                .any(|b| b["type"] != "image" || !b["ref"].is_string())
        {
            return None;
        }
        // Only advertised image-only slots advance past the last UTF-8 byte.
        let end = if offset >= fragment.bytes {
            if !text.is_empty() || images.is_empty() {
                return None;
            }
            offset.checked_add(1)?
        } else {
            let end = offset.checked_add(text.len() as u64)?;
            if text.is_empty() || text.len() > 64 * 1024 || end > fragment.bytes {
                return None;
            }
            end
        };
        if end > fragment.limit
            || fragment.next != (end < fragment.limit).then_some(end)
            || fragment
                .last
                .is_some_and(|last| offset > last || (offset == last) != fragment.next.is_none())
            || fragment.start.is_some_and(|from| {
                // The new fragment must link back to its neighbour.
                if offset < from {
                    fragment.next != Some(from)
                } else {
                    offset == from || fragment.previous != Some(from)
                }
            })
            || data["start"].as_u64()? != offset
            || fragment.previous.is_some() != (offset > 0)
            || fragment.previous.is_some_and(|p| p >= offset)
        {
            return None;
        }
        fragment.start = Some(offset);
        let mut content = vec![json!({"type":"text","text":text})];
        if offset == 0 {
            content.extend(fragment.images.iter().cloned());
        }
        content.extend(images.iter().cloned());
        if self.messages[0]["role"] == "bashExecution" {
            self.messages[0]["output"] = json!(text);
        } else {
            self.messages[0]["content"] = Value::Array(content);
        }
        Some(self)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Before,
    After,
    Initial,
}

enum Fetch {
    Page(String),
    Chunk(Page, u64),
}

#[derive(Default)]
pub(super) struct History {
    epoch: u64,
    refreshing: bool,
    refresh_on_return: bool,
    changed_during_refresh: bool,
    stale_generations: HashSet<String>,
    pending_generations: HashSet<String>,
    manual_retry: bool,
    // None for local sessions and known legacy/truncated snapshots.
    checkpoint_total: Option<u64>,
    pages: VecDeque<Page>,
    projected: usize,
    // When the newest page leaves the window the event reducer keeps going
    // here, not in the older rows the reader is looking at.
    detached: Option<Transcript>,
    status: Option<SharedString>,
    retry: Option<(Side, Fetch)>,
}

impl History {
    pub(super) fn clear(&mut self) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            ..Default::default()
        };
    }

    pub(super) fn renewing_tail(&self) -> bool {
        self.refresh_on_return && self.detached.is_none()
    }

    pub(super) fn defer_refresh(&mut self) -> bool {
        // Even a rejected get_messages retires the server's old cursors.
        // Never start one while they are still needed to rejoin the tail.
        if self.detached.is_none() {
            return false;
        }
        self.refresh_on_return = true;
        true
    }

    pub(super) fn begin_refresh(&mut self) -> u64 {
        let epoch = self.invalidate();
        self.changed_during_refresh = false;
        self.refreshing = true;
        epoch
    }

    pub(super) fn live_changed(&mut self) {
        self.changed_during_refresh |= self.refreshing;
        // A failed fragment may be retried unchanged, but not after a new
        // live event, even when no request was in flight at the time.
        if !self.pending_generations.is_empty() {
            self.stale_generations
                .extend(self.pending_generations.drain());
        }
    }

    // A generation raced by live events stays stale across retries, even
    // when hidden messages make its total look sufficient. A failed chunk
    // alone does not disqualify an otherwise current generation.
    fn stale_checkpoint(&mut self, page: Option<&Page>) -> bool {
        if self.changed_during_refresh {
            if let Some(page) = page {
                self.stale_generations
                    .insert(page.bounds.generation.clone());
            }
            return true;
        }
        page.is_some_and(|p| self.stale_generations.contains(&p.bounds.generation))
    }

    pub(super) fn finish_refresh(&mut self, epoch: u64) -> bool {
        if !self.current(epoch) {
            return false;
        }
        self.refreshing = false;
        true
    }

    pub(super) fn invalidate(&mut self) -> u64 {
        self.refreshing = false;
        self.epoch = self.epoch.wrapping_add(1);
        self.status = None;
        self.retry = None;
        self.epoch
    }

    pub(super) fn current(&self, epoch: u64) -> bool {
        self.epoch == epoch
    }

    fn edge(&self, side: Side) -> Option<&Page> {
        match side {
            Side::Before => self.pages.front(),
            _ => self.pages.back(),
        }
    }

    fn project(&mut self, side: Side, page: Page, transcript: &mut Transcript) -> isize {
        let old_len = self.projected;
        let mut removed = None;
        // Byte length is not a valid reverse cursor (UTF-8 boundaries).
        // Older hosts without historyLast only provide offset zero.
        // Leave the newer pages reloadable via 'after', never display them
        // directly beside the first fragment with unread bytes in between.
        let entering_fragment = side == Side::Before
            && page.fragment.as_ref().is_some_and(|f| f.next.is_some())
            && self
                .pages
                .front()
                .is_some_and(|p| p.bounds.start != page.bounds.start);
        let side = if entering_fragment {
            Side::Initial
        } else {
            side
        };
        match side {
            Side::Initial => self.pages.clear(),
            Side::Before if self.pages.len() == WINDOW => {
                self.pages.pop_back();
            }
            Side::After if self.pages.len() == WINDOW => removed = self.pages.pop_front(),
            _ => {}
        }
        if side == Side::Before {
            self.pages.push_front(page);
        } else {
            self.pages.push_back(page);
        }
        // Parse the whole window together: a tool call and its result can
        // straddle the page seam. Item counts, unlike message counts, include tools.
        let mut projection = Transcript::default();
        let messages: Vec<_> = self
            .pages
            .iter()
            .flat_map(|p| p.messages.iter().cloned())
            .collect();
        projection.load_window(&messages, true);
        self.projected = projection.items.len();
        let mut prefix = Transcript::default();
        let delta = if side == Side::Before {
            prefix.load_window(&messages[self.pages[0].messages.len()..], true);
            self.projected as isize - prefix.items.len() as isize
        } else if removed.is_some() {
            let end = messages.len() - self.pages[WINDOW - 1].messages.len();
            prefix.load_window(&messages[..end], true);
            prefix.items.len() as isize - old_len as isize
        } else {
            0
        };
        let latest = self.pages.back().unwrap();
        let at_end = latest.bounds.after.is_none()
            && latest.fragment.as_ref().is_none_or(|f| f.next.is_none());
        if at_end {
            let prior = if let Some(live) = self.detached.take() {
                *transcript = live;
                0
            } else {
                old_len
            };
            transcript.replace_history(prior, projection);
        } else {
            if self.detached.is_none() {
                let mut live = std::mem::take(transcript);
                live.replace_history(old_len, Transcript::default());
                self.detached = Some(live);
            }
            projection.running = self.detached.as_ref().unwrap().running;
            *transcript = projection;
        }
        delta
    }

    pub(super) fn detached(&mut self) -> Option<&mut Transcript> {
        self.detached.as_mut()
    }
}

fn checkpoint_rows(transcript: &Transcript, projected: usize) -> usize {
    transcript
        .items
        .iter()
        .skip(projected)
        .filter(|item| !matches!(item, Item::Notice { .. } | Item::CommandOutput { .. }))
        .count()
}

// Compare persisted fields only: streaming, running and tool duration are local.
fn same_row(old: &Item, new: &Item) -> bool {
    macro_rules! compare {
        ($kind:ident, $($field:ident),+) => {
            if let Item::$kind { $($field),+, .. } = old {
                let expected = ($($field),+);
                return matches!(new, Item::$kind { $($field),+, .. } if ($($field),+) == expected);
            }
        };
    }
    compare!(User, text, images);
    compare!(Assistant, blocks, error);
    compare!(Tool, call_id, name, args, status, output, images, details);
    compare!(Shell, command, output, exit_code);
    compare!(Custom, kind, text, details);
    false
}

impl SessionView {
    /// Shell rows belong to the same live tail as incoming agent events.
    /// Paging is suspended while a shell is active, so its index stays valid.
    pub(super) fn live_transcript(&mut self) -> &mut Transcript {
        self.history.live_changed();
        self.history.detached().unwrap_or(&mut self.transcript)
    }

    // After a settled turn, renew the snapshot instead of growing an
    // unbounded suffix. While browsing, defer renewal (which retires the
    // cursors) until we reach the newest page again.
    pub(super) fn bound_live_history(&mut self, cx: &mut Context<Self>) {
        let Some(total) = self.history.checkpoint_total else {
            return;
        };
        if self.active_shell.is_some() || self.transcript.running {
            return;
        }
        let count = self.history.detached.as_ref().map_or_else(
            || checkpoint_rows(&self.transcript, self.history.projected),
            |live| checkpoint_rows(live, 0),
        );
        // Short snapshots carry no capability bit. Probe once they grow
        // past the first page; never discard a suffix to enforce this limit.
        let initial = if self.history.pages.is_empty() {
            total as usize
        } else {
            0
        };
        if count > 0 && initial.saturating_add(count) > PAGE_SIZE {
            self.history.refresh_on_return = true;
        }
        if self.history.renewing_tail() && !self.history.refreshing && !self.history.manual_retry {
            self.refresh_history(cx);
        }
    }

    fn accept_checkpoint(
        &mut self,
        data: &Value,
        messages: &[Value],
        page: Option<&Page>,
        cx: &mut Context<Self>,
    ) -> bool {
        if data["omittedMessages"].as_u64().unwrap_or_default() > 0
            || !data["historyError"].is_null()
        {
            if self.history.pages.is_empty()
                && data["historyError"].is_null()
                && data["historyPage"].is_null()
            {
                // A previously short legacy host hit its truncation limit.
                // Keep the complete local view without repeatedly probing.
                self.history.clear();
                self.transcript.notice(
                    gentle_core::transcript::NoticeLevel::Warning,
                    language::text(cx, "session.history.omitted"),
                );
            }
            return false;
        }
        // Never automatically replay a rejected unversioned checkpoint.
        self.history.manual_retry = data["historyPage"].is_null();
        if self.history.stale_checkpoint(page)
            || self.active_shell.is_some()
            || self.transcript.running
            || messages.is_empty()
            || messages.iter().any(|m| !m["role"].is_string())
        {
            return false;
        }
        // Only persisted rows contribute to a lower bound on host messages.
        let live = checkpoint_rows(&self.transcript, self.history.projected);
        let minimum = self
            .history
            .checkpoint_total
            .unwrap_or_default()
            .saturating_add(live as u64);
        match page {
            Some(page) => {
                page.bounds.after.is_none()
                    && page.bounds.total >= minimum
                    && self
                        .history
                        .pages
                        .back()
                        .is_none_or(|old| old.bounds.generation != page.bounds.generation)
            }
            None if self.history.pages.is_empty() && data["historyPage"].is_null() => {
                // Hidden records can mask missing rows. Consume matches in order,
                // including the initial snapshot, so duplicates count only once.
                let mut snapshot = Transcript::default();
                snapshot.load_messages(messages);
                let mut rows = snapshot.items.iter();
                self.transcript.items.iter().all(|old| {
                    matches!(old, Item::Notice { .. } | Item::CommandOutput { .. })
                        || rows.any(|new| same_row(old, new))
                })
            }
            None => false,
        }
    }

    pub(super) fn stage_checkpoint(
        &mut self,
        page: Option<Page>,
        data: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let Some((data, messages)) = data.and_then(|d| Some((d, d["messages"].as_array()?))) else {
            self.renewal_status(cx);
            return;
        };
        if let Some(page) = &page {
            self.history
                .pending_generations
                .insert(page.bounds.generation.clone());
        }
        if !self.accept_checkpoint(data, messages, page.as_ref(), cx) {
            if self.history.renewing_tail() {
                self.renewal_status(cx);
            }
        } else if let Some(fetch) = page.as_ref().and_then(|p| p.request(Side::Initial)) {
            self.fetch_history(Side::Initial, fetch, cx);
        } else {
            self.commit_checkpoint(page, messages, cx);
        }
    }

    fn commit_checkpoint(
        &mut self,
        page: Option<Page>,
        messages: &[Value],
        cx: &mut Context<Self>,
    ) {
        // Agent notices and command output have no persisted counterpart.
        // Keep them in the live suffix, including arrivals during either RPC.
        let local = self
            .transcript
            .items
            .drain(self.history.projected.min(self.transcript.items.len())..)
            .filter(|item| matches!(item, Item::Notice { .. } | Item::CommandOutput { .. }))
            .collect::<Vec<_>>();
        let messages = page.as_ref().map_or(messages, |p| p.messages.as_slice());
        // A complete short response cannot distinguish a capable host from a legacy one.
        let count = messages.len();
        self.apply_messages(messages);
        self.install_history(page, Some(count), cx);
        self.transcript.items.extend(local);
    }

    pub(super) fn install_history(
        &mut self,
        page: Option<Page>,
        complete: Option<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.history.clear();
        if !matches!(self.link(), Some(Link::Remote(_))) {
            return false;
        }
        self.history.projected = self.transcript.items.len();
        self.history.checkpoint_total = complete.filter(|&n| n <= PAGE_SIZE).map(|n| n as u64);
        let Some(page) = page.filter(|p| p.bounds.after.is_none()) else {
            return false;
        };
        if page.messages.iter().any(|m| m["role"] == "toolResult") {
            self.transcript.load_window(&page.messages, true);
            self.history.projected = self.transcript.items.len();
        }
        self.history.checkpoint_total = Some(page.bounds.total);
        let needs_fragment = page.fragment.as_ref().is_some_and(|f| f.start.is_none());
        self.history.pages.push_back(page);
        if needs_fragment {
            self.fetch_edge(Side::Initial, cx);
        }
        true
    }

    pub(super) fn history_status(&self) -> Option<SharedString> {
        self.history.status.clone()
    }

    pub(super) fn renewal_status(&mut self, cx: &mut Context<Self>) {
        self.history.status = Some(if self.history.refreshing {
            language::text(cx, "session.history.loading").into()
        } else {
            language::text(cx, "session.history.retry").into()
        });
    }

    pub(super) fn history_retry(&mut self, cx: &mut Context<Self>) {
        if let Some((side, fetch)) = self.history.retry.take() {
            self.fetch_history(side, fetch, cx);
        } else if self.history.renewing_tail() && self.history.status.is_some() {
            self.history.manual_retry = false;
            self.bound_live_history(cx);
        }
    }

    pub(super) fn history_scroll(&mut self, top: bool, bottom: bool, cx: &mut Context<Self>) {
        let failed = self.history.retry.as_ref().map(|(side, _)| *side);
        if self.history.refreshing
            || (self.history.status.is_some() && failed.is_none())
            || failed == Some(Side::Initial)
            || self.reconnecting
            || self.active_shell.is_some()
        {
            return;
        }
        if top && failed != Some(Side::Before) && self.fetch_edge(Side::Before, cx) {
            return;
        }
        if bottom && failed != Some(Side::After) {
            self.fetch_edge(Side::After, cx);
        }
    }

    fn fetch_edge(&mut self, side: Side, cx: &mut Context<Self>) -> bool {
        let Some(fetch) = self.history.edge(side).and_then(|page| page.request(side)) else {
            return false;
        };
        self.fetch_history(side, fetch, cx);
        true
    }

    fn fetch_history(&mut self, side: Side, fetch: Fetch, cx: &mut Context<Self>) {
        if !matches!(self.link(), Some(Link::Remote(_))) {
            return;
        }
        let command = match &fetch {
            Fetch::Page(cursor) => json!({"type":"get_history_page","cursor":cursor}),
            Fetch::Chunk(page, offset) => {
                json!({"type":"get_history_chunk","ref":page.fragment.as_ref().unwrap().reference,"offset":offset})
            }
        };
        let checkpoint = side == Side::Initial && self.history.renewing_tail();
        let epoch = if checkpoint {
            self.history.begin_refresh()
        } else {
            self.history.invalidate()
        };
        self.history.status = Some(language::text(cx, "session.history.loading").into());
        cx.notify();
        self.request(command, cx, move |this, result, cx| {
            if !this.history.current(epoch) {
                return;
            }
            this.history.status = None;
            let page = result
                .ok()
                .filter(|_| this.active_shell.is_none())
                .and_then(|data| match &fetch {
                    Fetch::Page(_) => Page::parse(&data).filter(|p| {
                        this.history
                            .edge(side)
                            .is_some_and(|edge| edge.adjacent(p, side))
                    }),
                    Fetch::Chunk(page, offset) => page.clone().fill(&data, *offset),
                });
            if checkpoint {
                this.history.finish_refresh(epoch);
                if let Fetch::Chunk(candidate, _) = &fetch
                    && !this.history.stale_checkpoint(Some(candidate))
                    && let Some(page) = page
                    && !this.transcript.running
                {
                    this.commit_checkpoint(Some(page), &[], cx);
                } else {
                    // The host may already have retired our cursors. Retry the
                    // entire checkpoint, never an old edge or a stale chunk.
                    this.renewal_status(cx);
                }
                return;
            }
            let Some(page) = page else {
                this.history.status = Some(language::text(cx, "session.history.retry").into());
                this.history.retry = Some((side, fetch));
                return;
            };
            if matches!(fetch, Fetch::Page(_))
                && let Some(fragment) = &page.fragment
            {
                // Enter at the seam shared with the existing window.
                let offset = if side == Side::Before {
                    fragment.last.unwrap_or(0)
                } else {
                    0
                };
                this.fetch_history(side, Fetch::Chunk(page, offset), cx);
                return;
            }
            this.history_capture_anchor();
            let delta = this.history.project(side, page, &mut this.transcript);
            this.history_restore_anchor(delta, cx);
            if this.history.refresh_on_return
                && this.history.detached.is_none()
                && !this.transcript.running
            {
                this.bound_live_history(cx);
            }
        });
    }
}
