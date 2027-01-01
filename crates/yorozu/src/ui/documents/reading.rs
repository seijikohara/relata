//! Reads and counts the documents.

use std::{cell::OnceCell, sync::Arc, time::Duration};

use gpui_kit::{AppContext as _, Context, SharedString, Window};
use yorozu_core::{
    Control, Data, Document, DocumentChange, DocumentPage, DocumentQuery, Error, Mark, PlaceKind,
    StoreKind,
};

use super::{
    DocumentsTab, Refusals, View,
    columns::{Columns, ID, has_key_fields},
    documents,
    order::Order,
    pending::Key,
};
use crate::{settings::Settings, ui::notices};

const NO_IDENTIFIER: &str = "The document has no field _id, so Yorozu cannot find it again on the \
                             server. Change it in a console.";

/// The condition and the order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Query {
    pub filter: String,
    pub order: Order,
}

/// A document that the database has.
#[derive(Clone)]
pub(super) struct Stored {
    pub key: Key,
    pub document: Arc<Document>,
    /// The reason of the document against changes, after the first question of the app.
    pub refusal: OnceCell<Option<SharedString>>,
}

/// The documents that the app has read.
pub(super) struct Content {
    store: StoreKind,
    pub documents: Vec<Stored>,
    pub columns: Columns,
    /// The start of the next page.
    pub next: Option<Mark>,
    /// The query of the documents. The next page needs the same one.
    pub query: Option<DocumentQuery>,
    pub elapsed: Duration,
    /// Whether the app read documents before the server got changes without a clear end. Such a
    /// document does not tell whether the server has the changes.
    pub is_outdated: bool,
}

/// The state of the last request to the server.
#[derive(Clone, Debug)]
pub(super) enum Reading {
    /// The first page replaces all documents.
    First(Control),
    More(Control),
    Done,
    /// The user stopped the request.
    Stopped,
    Failed(SharedString),
}

/// The number of documents that meet the condition.
#[derive(Clone, Debug, Default)]
pub(super) enum Count {
    #[default]
    Unknown,
    Counting(Control),
    Known(u64),
}

impl Content {
    pub fn new(store: StoreKind, kind: PlaceKind) -> Self {
        Self {
            store,
            documents: Vec::new(),
            columns: Columns::new(store, kind),
            next: None,
            query: None,
            elapsed: Duration::ZERO,
            is_outdated: false,
        }
    }

    fn add(&mut self, page: DocumentPage) {
        for document in page.documents {
            let has_identifier = if has_key_fields(self.store) {
                self.columns.add_keys(&document.id);
                // The user can have no permission to read the keys of a table.
                document.id.fields().is_some_and(|key| !key.is_empty())
            } else {
                let is_object = matches!(document.value, Data::Object(_));
                !is_object || document.value.get(ID).is_some()
            };
            self.columns.add(&document.value);
            let key = if has_identifier {
                Key::of(&document)
            } else {
                Key::Position(self.documents.len())
            };
            self.documents.push(Stored {
                key,
                document: Arc::new(document),
                refusal: OnceCell::new(),
            });
        }
        self.next = page.next;
        self.elapsed = page.elapsed;
    }
}

/// Returns a change that the store refuses if a document accepts no change at all. The function
/// returns nothing if the document cannot have such a reason.
fn probe(kind: StoreKind, document: &Document) -> Option<DocumentChange> {
    let deletion = DocumentChange::Delete(document.clone());
    match kind {
        // A deletion compares all attributes, so DynamoDB refuses the deletion of a large item.
        // The user can still change some of its attributes.
        StoreKind::DynamoDb => Some(DocumentChange::Replace {
            before: document.clone(),
            after: document.value.clone(),
        }),
        // A row without a part of its key only shows the static values of its partition.
        StoreKind::Cassandra => {
            let mut key = document.id.fields().into_iter().flatten();
            key.any(|(_, value)| *value == Data::Null)
                .then_some(deletion)
        }
        _ => Some(deletion),
    }
}

impl DocumentsTab {
    pub(super) fn is_reading(&self) -> bool {
        matches!(self.reading, Reading::First(_) | Reading::More(_))
    }

    /// Stops the request that the user sees.
    pub(super) fn stop_reading(&self) {
        if let Reading::First(control) | Reading::More(control) = &self.reading {
            control.cancel();
        }
    }

    /// Stops all requests, because nobody needs their answers.
    pub(super) fn stop_requests(&mut self) {
        self.stop_reading();
        if let Count::Counting(control) = &self.count {
            control.cancel();
        }
        self.description.reset();
    }

    /// Reads the first page and the visible structure again, because the documents changed.
    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.description.reset();
        if self.view == View::Structure {
            self.describe_place(window, cx);
        }
        self.load(window, cx);
    }

    /// Reads the first page. The table shows the earlier documents until the answer.
    pub(super) fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_reading();
        if let Count::Counting(control) = &self.count {
            control.cancel();
        }
        self.count = Count::Unknown;
        self.count_request += 1;
        let query = DocumentQuery {
            filter: self.query.filter.clone(),
            sort: self.query.order.clone(),
            page_size: Settings::get(cx).page_size(),
        };
        let control = Control::default();
        self.reading = Reading::First(control.clone());
        self.read(query, None, control, window, cx);
    }

    /// Adds the next page.
    pub(super) fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(next), Some(query)) = (self.content.next.clone(), self.content.query.clone())
        else {
            return;
        };
        if self.is_reading() {
            return;
        }
        let control = Control::default();
        self.reading = Reading::More(control.clone());
        self.read(query, Some(next), control, window, cx);
    }

    fn read(
        &mut self,
        query: DocumentQuery,
        after: Option<Mark>,
        control: Control,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request += 1;
        let request = self.request;
        let (store, place) = (self.store.clone(), self.place.clone());
        let reading = cx.background_spawn(async move {
            let page = documents(&store)?.page(&place, &query, after.as_ref(), &control)?;
            Ok::<_, Error>((query, page, after.is_none()))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = reading.await;
            // The tab can be closed.
            let _ = this.update_in(cx, |this, window, cx| {
                if this.request != request {
                    return;
                }
                match result {
                    Ok((query, page, is_first)) => {
                        this.reading = Reading::Done;
                        if is_first {
                            this.content = super::Content::new(this.store.kind(), this.place.kind);
                            this.content.query = Some(query);
                        }
                        this.content.add(page);
                        if is_first {
                            this.show_example(window, cx);
                        }
                        this.resolve_unclear(window, cx);
                        this.find_refusals();
                        this.show_content(cx);
                        this.leave_lost_field(window, cx);
                    }
                    Err(error) => this.fail(error, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn fail(&mut self, error: Error, cx: &mut Context<Self>) {
        self.reading = match error {
            Error::Canceled => Reading::Stopped,
            error => {
                let text = error.to_string().into();
                if let Error::Syntax(problem) = error {
                    // The field with the condition shows the problem.
                    self.condition_problem = Some(problem);
                }
                Reading::Failed(text)
            }
        };
        cx.notify();
    }

    /// Shows an example for the key of the table. Some stores know the key only after the first
    /// page.
    fn show_example(&self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = super::placeholder(&self.store, &self.place);
        self.condition.update(cx, |condition, cx| {
            condition.set_placeholder(placeholder, window, cx);
        });
    }

    /// Asks the store without the server which changes the place accepts.
    fn find_refusals(&mut self) {
        let Ok(documents) = documents(&self.store) else {
            return;
        };
        let refusal = |change: Result<DocumentChange, Error>| {
            let plan = change.and_then(|change| documents.plan(&self.place, &[change]));
            plan.err()
                .map(|error| SharedString::from(error.to_string()))
        };
        if has_key_fields(self.store.kind()) {
            // The store examines the types of a key, so a document without content would have a
            // reason of its own. Without changes, only the place can have one.
            let plan = documents.plan(&self.place, &[]);
            let reason = plan
                .err()
                .map(|error| SharedString::from(error.to_string()));
            self.refusals = Refusals {
                insert: reason.clone(),
                change: reason,
            };
            return;
        }
        // A document without content has no reason of its own.
        let empty = Document {
            id: Data::text("empty"),
            value: self.blank(),
            version: None,
        };
        // A part of a graph without its properties is possibly not complete.
        let insert = (!self.is_graph())
            .then(|| {
                let blank = documents.settle(self.blank(), true);
                refusal(blank.map(DocumentChange::Insert))
            })
            .flatten();
        // A search engine refuses a change without the version of a document. All its places
        // accept changes, so only a document can have a reason.
        let change = (self.store.kind() != StoreKind::Search)
            .then(|| refusal(Ok(DocumentChange::Delete(empty))))
            .flatten();
        self.refusals = Refusals { change, insert };
    }

    /// Explains why a document accepts no change, although the place accepts changes.
    pub(super) fn document_refusal(&self, key: &Key) -> Option<SharedString> {
        if self.refusals.change.is_some() || matches!(key, Key::New(_)) {
            return None;
        }
        let kind = self.store.kind();
        if matches!(key, Key::Position(_)) && !has_key_fields(kind) {
            return Some(NO_IDENTIFIER.into());
        }
        let mut stored = self.content.documents.iter();
        let stored = stored.find(|stored| stored.key == *key)?;
        let refusal = stored.refusal.get_or_init(|| {
            let change = probe(kind, &stored.document)?;
            let plan = documents(&self.store).and_then(|all| all.plan(&self.place, &[change]));
            plan.err().map(|error| error.to_string().into())
        });
        refusal.clone()
    }

    /// Explains why the place or the document accepts no change. A new document accepts all
    /// changes.
    pub(super) fn change_refusal(&self, key: &Key) -> Option<SharedString> {
        if matches!(key, Key::New(_)) {
            return None;
        }
        let place = self.refusals.change.clone();
        place.or_else(|| self.document_refusal(key))
    }

    /// Counts the documents that meet the condition.
    pub(super) fn count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let control = Control::default();
        self.count = Count::Counting(control.clone());
        self.count_request += 1;
        let request = self.count_request;
        let (store, place) = (self.store.clone(), self.place.clone());
        // The number belongs to the documents in the table.
        let query = self.content.query.clone();
        let filter = query.map_or_else(|| self.query.filter.clone(), |query| query.filter);
        let counting =
            cx.background_spawn(async move { documents(&store)?.count(&place, &filter, &control) });
        cx.spawn_in(window, async move |this, cx| {
            let result = counting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.count_request != request {
                    return;
                }
                this.count = match result {
                    Ok(count) => Count::Known(count),
                    Err(error) => {
                        if error != Error::Canceled {
                            let title = format!("Cannot count the {}s", this.words.one);
                            notices::show_error(title, error.to_string(), window, cx);
                        }
                        Count::Unknown
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
