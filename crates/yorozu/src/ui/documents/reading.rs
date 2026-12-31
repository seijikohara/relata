//! Reads and counts the documents.

use std::{sync::Arc, time::Duration};

use gpui_kit::{AppContext as _, Context, SharedString, Window};
use yorozu_core::{
    Control, Document, DocumentChange, DocumentPage, DocumentQuery, Error, Mark, PlaceKind,
};

use super::{
    DocumentsTab, Refusals, View, columns::Columns, documents, order::Order, pending::Key,
};
use crate::{settings::Settings, ui::notices};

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
}

/// The documents that the app has read.
pub(super) struct Content {
    pub documents: Vec<Stored>,
    pub columns: Columns,
    /// The start of the next page.
    pub next: Option<Mark>,
    /// The query of the documents. The next page needs the same one.
    pub query: Option<DocumentQuery>,
    pub elapsed: Duration,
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
    pub fn new(kind: PlaceKind) -> Self {
        Self {
            documents: Vec::new(),
            columns: Columns::new(kind),
            next: None,
            query: None,
            elapsed: Duration::ZERO,
        }
    }

    fn add(&mut self, page: DocumentPage) {
        for document in page.documents {
            self.columns.add(&document.value);
            self.documents.push(Stored {
                key: Key::of(&document),
                document: Arc::new(document),
            });
        }
        self.next = page.next;
        self.elapsed = page.elapsed;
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
                            this.content = super::Content::new(this.place.kind);
                            this.content.query = Some(query);
                        }
                        this.content.add(page);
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
        // A part of a graph without its properties is possibly not complete.
        let insert = (!self.is_graph())
            .then(|| {
                let blank = documents.settle(self.blank(), true);
                refusal(blank.map(DocumentChange::Insert))
            })
            .flatten();
        let first = self.content.documents.first();
        let change = first.map(|stored| Ok(DocumentChange::Delete((*stored.document).clone())));
        let change = change.and_then(refusal);
        self.refusals = Refusals {
            change: change.or_else(|| insert.clone()),
            insert,
        };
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
