//! The keys that the app read from the server.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui_kit::{App, AppContext as _, Context, Window};
use yorozu_core::{
    Control, DataStore, Error, KeyEntry, KeyName, KeyPage, KeyQuery, Keys, Mark, Place,
};

use super::{KeysTab, Reading, failure};
use crate::{format, settings::Settings};

/// A key with the time at which the app read it.
#[derive(Clone, Debug)]
pub struct Key {
    pub entry: KeyEntry,
    pub read_at: Instant,
    /// Whether a later request did not find the key.
    pub is_gone: bool,
}

impl Key {
    pub fn new(entry: KeyEntry, read_at: Instant) -> Self {
        Self {
            entry,
            read_at,
            is_gone: false,
        }
    }

    /// Returns the time until the server deletes the key.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let passed = now.saturating_duration_since(self.read_at);
        let expires_in = self.entry.expires_in?;
        Some(expires_in.saturating_sub(passed))
    }
}

/// The result of the requests for one condition.
#[derive(Default)]
pub struct Scan {
    /// The conditions of the keys. The fields can have other conditions already.
    query: Option<KeyQuery>,
    pub keys: Vec<Key>,
    /// The positions of the keys. A server can return a key twice.
    positions: HashMap<KeyName, usize>,
    pub next: Option<Mark>,
    examined: u64,
    pub reading: Reading,
    /// The number of the last request. An answer to an earlier one is too old.
    request: u64,
}

impl Scan {
    pub fn position(&self, name: &KeyName) -> Option<usize> {
        self.positions.get(name).copied()
    }

    pub fn key(&self, name: &KeyName) -> Option<&Key> {
        self.keys.get(self.position(name)?)
    }

    pub fn key_mut(&mut self, name: &KeyName) -> Option<&mut Key> {
        let position = self.position(name)?;
        self.keys.get_mut(position)
    }

    /// Returns whether a condition limits the keys.
    pub fn has_condition(&self) -> bool {
        let query = self.query.as_ref();
        query.is_some_and(|query| query.kind.is_some() || !query.pattern.is_empty())
    }

    fn add(&mut self, page: KeyPage, read_at: Instant) {
        for entry in page.entries {
            let position = self.keys.len();
            let name = entry.name.clone();
            let key = Key::new(entry, read_at);
            match self.positions.get(&name) {
                Some(position) => self.keys[*position] = key,
                None => {
                    self.positions.insert(name, position);
                    self.keys.push(key);
                }
            }
        }
        self.next = page.next;
        self.examined += page.examined;
    }

    /// Describes how much of the database the app read. `total` is the number of keys that
    /// the server reported earlier. The number of the examined keys is an estimate of the
    /// server, so the text for the end has no number.
    pub fn summary(&self, total: Option<u64>) -> String {
        let count = format::count(self.keys.len(), "key");
        if self.next.is_none() {
            return format!("{count}, all examined");
        }
        let examined = format::digits(self.examined as usize);
        match total.filter(|total| *total >= self.examined) {
            Some(total) => {
                let total = format::digits(total as usize);
                format!("{count}, {examined} of {total} examined")
            }
            None => format!("{count}, {examined} examined"),
        }
    }
}

/// Reads the keys after a mark. A condition can need several pages, so the function continues
/// until the server examined `extent` keys. The function blocks.
fn read_pages(
    keys: &dyn Keys,
    place: &Place,
    query: &KeyQuery,
    after: Option<&Mark>,
    extent: u64,
    control: &Control,
) -> Result<KeyPage, Error> {
    let mut page = keys.scan(place, query, after, control)?;
    while page.examined < extent
        && let Some(next) = &page.next
    {
        let more = keys.scan(place, query, Some(next), control)?;
        page.entries.extend(more.entries);
        page.next = more.next;
        page.examined += more.examined;
    }
    Ok(page)
}

/// Returns the keys of a store.
///
/// # Errors
///
/// Returns an error if the store has no keys.
pub fn keys(store: &DataStore) -> Result<&dyn Keys, Error> {
    let missing = || Error::NotPossible("This database has no keys.".to_owned());
    store.keys().ok_or_else(missing)
}

impl KeysTab {
    /// Reads the first keys that meet the conditions of the fields.
    pub(super) fn read_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scan.query = Some(KeyQuery {
            pattern: self.pattern.read(cx).value().trim().to_owned(),
            kind: self.kind,
            page_size: Settings::get(cx).page_size(),
        });
        self.request_keys(None, 0, window, cx);
    }

    /// Reads the part of the database that the list covers, with the same conditions.
    pub(super) fn read_keys_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.scan.keys.len();
        let extent = match self.scan.next {
            Some(_) => self.scan.examined,
            None => u64::MAX,
        };
        let Some(query) = &mut self.scan.query else {
            return;
        };
        let page_size = query.page_size;
        query.page_size = page_size.max(size);
        self.request_keys(None, extent, window, cx);
        if let Some(query) = &mut self.scan.query {
            query.page_size = page_size;
        }
    }

    /// Continues with the keys that the server did not examine yet.
    pub fn read_more_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(next), false) = (self.scan.next.clone(), self.scan.reading.is_running()) {
            self.request_keys(Some(next), 0, window, cx);
        }
    }

    pub fn stop_keys(&self) {
        self.scan.reading.stop();
    }

    fn request_keys(
        &mut self,
        after: Option<Mark>,
        extent: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(query) = self.scan.query.clone() else {
            return;
        };
        self.scan.reading.stop();
        self.scan.request += 1;
        let (request, control) = (self.scan.request, Control::default());
        let is_first = after.is_none();
        self.scan.reading = if is_first {
            Reading::First(control.clone())
        } else {
            Reading::More(control.clone())
        };
        let (store, place) = (self.store.clone(), self.place.clone());
        let answer = cx.background_spawn(async move {
            let keys = keys(&store)?;
            read_pages(keys, &place, &query, after.as_ref(), extent, &control)
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            // The tab can be closed.
            let _ = this.update_in(cx, |this, _, cx| {
                if this.scan.request == request {
                    this.show_keys(is_first, answer, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_keys(
        &mut self,
        is_first: bool,
        answer: Result<KeyPage, Error>,
        cx: &mut Context<Self>,
    ) {
        match answer {
            Ok(page) => {
                if is_first {
                    self.scan.keys.clear();
                    self.scan.positions.clear();
                    self.scan.examined = 0;
                }
                self.scan.add(page, now(cx));
                self.scan.reading = Reading::Done;
                self.update_rows();
                // A key that changed its name is still open.
                if self.selection.is_empty()
                    && let Some(name) = self.open.as_ref().map(|open| open.name.clone())
                {
                    self.select_name(&name);
                }
            }
            Err(error) => self.scan.reading = failure(&error),
        }
        cx.notify();
    }

    /// Returns the number of keys that the server reported for the database.
    pub(super) fn total(&self, cx: &App) -> Option<u64> {
        let store = self.connections.read(cx).store(&self.id)?;
        let entries = store.contents().into_iter();
        let mut entries = entries.filter(|entry| entry.place == self.place);
        entries.next()?.count
    }
}

/// Returns the time of the executor, which a test can change.
pub fn now(cx: &App) -> Instant {
    cx.background_executor().now()
}

#[cfg(test)]
mod tests {
    use yorozu_core::KeyKind;

    use super::*;

    fn page(names: &[&str], next: Option<&str>, examined: u64) -> KeyPage {
        let entries = names.iter().map(|name| KeyEntry {
            name: KeyName::new(*name),
            kind: KeyKind::Text,
            expires_in: Some(Duration::from_secs(10)),
            length: None,
            memory: None,
        });
        KeyPage {
            entries: entries.collect(),
            next: next.map(|next| Mark(next.to_owned())),
            examined,
        }
    }

    #[test]
    fn a_key_appears_once() {
        let mut scan = Scan::default();
        scan.add(page(&["a", "b"], Some("5"), 1_500), Instant::now());
        assert_eq!(
            scan.summary(Some(210_000)),
            "2 keys, 1,500 of 210,000 examined"
        );
        assert_eq!(scan.summary(Some(7)), "2 keys, 1,500 examined");
        scan.add(page(&["b", "c"], None, 500), Instant::now());
        assert_eq!(scan.keys.len(), 3);
        assert_eq!(scan.position(&KeyName::new("c")), Some(2));
        assert_eq!(scan.summary(Some(9)), "3 keys, all examined");
    }

    #[test]
    fn the_remaining_time_ends_at_zero() {
        let start = Instant::now();
        let mut scan = Scan::default();
        scan.add(page(&["a"], None, 1), start);
        let key = &scan.keys[0];
        let after = |seconds| key.remaining(start + Duration::from_secs(seconds));
        assert_eq!(after(4), Some(Duration::from_secs(6)));
        assert_eq!(after(40), Some(Duration::ZERO));
    }
}
