//! The sheet that shows the changes of a database without SQL before the server receives
//! them.
//!
//! A tab collects the changes of its place, and calls [`open`]. The sheet sends the changes
//! and tells the tab the results with a [`ReviewEvent`]. The sheet also offers to undo the
//! changes, and it shows the present values after a [`Error::Conflict`].

mod compare;
mod documents;
mod keys;
mod render;
mod send;
mod unordered;

use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, ListAlignment, ListOffset, ListState,
    ParentElement as _, SharedString, Subscription, Window,
    component::{
        WindowExt as _,
        dialog::{DialogEntrance, DialogId},
        input::EditorState,
    },
    px,
};
use yorozu_core::{
    ChangeKind, ChangePlan, ChangeReport, Control, DataStore, Error, Permit, Place, StoreKind,
};

pub use documents::DocumentChanges;
pub(in crate::ui) use documents::{changed_fields, stored_form};
pub use keys::{KeyChanges, period};
pub(in crate::ui) use unordered::{align, sorted};

use send::{Conflict, Outcome, is_refusal, send};

use crate::{
    format,
    model::{ConnectionId, Connections},
    ui::{
        console::highlight,
        dialogs::{Dialog, keep_open},
        notices,
        sidebar::place_in_sentence,
    },
};

const WIDTH: f32 = 880.;
/// The number of changes and of commands on the sheet. The server still receives all of
/// them.
const SHOWN_CHANGES: usize = 300;
/// The number of characters of a command on the sheet.
const SHOWN_CHARACTERS: usize = 20_000;
/// The height above and below the visible part where the list draws changes in advance.
const LIST_OVERDRAW: f32 = 460.;
const NO_UNDO: &str = "Yorozu cannot undo them, because it cannot restore the earlier content.";

/// The kind of the changes, and the place that they concern.
pub trait Subject: Clone + Send + Sync + 'static {
    /// A change, such as [`yorozu_core::DocumentChange`].
    type Change: Clone + Send + Sync + 'static;

    /// Returns the place of all changes.
    fn place(&self) -> &Place;

    /// Describes a change for the user.
    fn describe(&self, change: &Self::Change) -> Description;

    /// Identifies the documents or the keys that a change needs. The list is empty for a
    /// new document.
    fn targets(&self, change: &Self::Change) -> Vec<String>;

    /// Writes the commands of the changes without the server.
    ///
    /// # Errors
    ///
    /// Returns an error if the place does not support one of the changes.
    fn plan(&self, store: &DataStore, changes: &[Self::Change]) -> Result<ChangePlan, Error>;

    /// Performs the changes. The function blocks.
    ///
    /// # Errors
    ///
    /// Returns an error if no change reached the server.
    fn apply(
        &self,
        store: &DataStore,
        changes: &[Self::Change],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<Self::Change>, Error>;

    /// Reads what the server has in place of the content that the user saw. Returns `None`
    /// for new content. The function blocks.
    ///
    /// `is_refused` tells whether the server refused the change. The reason can then also be a
    /// part that the change keeps.
    ///
    /// # Errors
    ///
    /// Returns an error if the server rejects the request.
    fn current(
        &self,
        store: &DataStore,
        change: &Self::Change,
        is_refused: bool,
        control: &Control,
    ) -> Result<Option<Current>, Error>;
}

/// A change in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Description {
    pub kind: ChangeKind,
    /// Identifies the document or the key.
    pub title: String,
    /// The parts that differ after the change.
    pub fields: Vec<FieldChange>,
}

/// A part that a change adds, replaces, or removes. The texts are short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldChange {
    pub name: String,
    /// `None` for a new part.
    pub before: Option<String>,
    /// `None` for a removed part.
    pub after: Option<String>,
}

/// What the server has in place of the content that the user saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Current {
    /// The parts that another user changed.
    Values(Vec<CurrentValue>),
    /// The server does not have the document or the key any more.
    Missing,
}

/// A part that another user changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentValue {
    /// The name of [`FieldChange::name`] for the same part.
    pub name: String,
    /// The present value, or `None` if the server does not have the part any more.
    pub value: Option<String>,
}

/// Something that the owner of the changes has to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewEvent {
    /// The server receives the changes. The text explains what happens if the window
    /// closes now, for `unfinished_work`. The next event `Working(None)` ends the work.
    Working(Option<String>),
    /// The server performed the first changes of the list. The owner removes the same
    /// number of changes from the start of its list, and reads the content again. The number
    /// is 0 if the server possibly has the changes of the list. They stay in the list, and the
    /// user decides after a look at the present content.
    Applied(usize),
    /// The server possibly performed a part of the changes, and nobody knows which part. The
    /// owner removes this number of changes from the start of its list, and reads the content
    /// again. The event replaces [`Self::Applied`] for the same attempt. The changes after
    /// the removed ones did not reach the server.
    Incomplete(usize),
    /// The server has earlier content again, or possibly a part of it. The owner reads the
    /// content again.
    Reverted,
    /// The owner removes all remaining changes.
    Discarded,
}

/// The changes for the sheet.
pub struct Request<S: Subject> {
    pub connections: Entity<Connections>,
    pub id: ConnectionId,
    pub store: Arc<DataStore>,
    pub subject: S,
    /// The changes in the order for the server.
    pub changes: Vec<S::Change>,
}

type Report = Rc<dyn Fn(ReviewEvent, &mut Window, &mut App)>;

impl<S: Subject> Clone for Request<S> {
    fn clone(&self) -> Self {
        Self {
            connections: self.connections.clone(),
            id: self.id.clone(),
            store: self.store.clone(),
            subject: self.subject.clone(),
            changes: self.changes.clone(),
        }
    }
}

impl FieldChange {
    pub fn new(
        name: impl Into<String>,
        before: impl Into<String>,
        after: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            before: Some(before.into()),
            after: Some(after.into()),
        }
    }

    pub fn added(name: impl Into<String>, after: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            before: None,
            after: Some(after.into()),
        }
    }

    pub fn removed(name: impl Into<String>, before: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            before: Some(before.into()),
            after: None,
        }
    }
}

/// Shows changes before the server receives them. Without changes, the function does
/// nothing.
///
/// The sheet never calls `report` before the function returns, so an owner can open the
/// sheet during its own update.
pub fn open<S: Subject>(
    request: Request<S>,
    report: impl Fn(ReviewEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    show(request, Direction::Apply, Rc::new(report), window, cx);
}

/// What the button of the sheet does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Apply,
    /// Restores the content before other changes.
    Undo,
}

enum State {
    Idle,
    Running(Control),
    Failed(Failure),
}

struct Failure {
    message: SharedString,
    /// The row of the change that the server refused, if the server names it.
    position: Option<usize>,
    /// The present content for the changes that can have a conflict.
    conflicts: Vec<Conflict>,
    end: End,
}

/// What Yorozu knows about the remaining changes after a failure.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The server does not have the changes.
    Refused,
    /// The connection ended before the answer, so the server has the changes or not.
    Unclear,
    /// The server possibly performed a part of the changes. The user cannot send them again.
    Incomplete,
}

impl End {
    fn of(error: &Error) -> Self {
        match error {
            Error::Incomplete(_) => Self::Incomplete,
            // Yorozu cannot tell whether the connection ended before the server received the
            // changes.
            Error::Unclear(_)
            | Error::CommitUnknown
            | Error::ConnectionLost(_)
            | Error::CancelFailed(_) => Self::Unclear,
            _ => Self::Refused,
        }
    }
}

struct Review<S: Subject> {
    /// The changes that the server does not have yet.
    request: Request<S>,
    direction: Direction,
    report: Report,
    dialog: Option<DialogId>,
    descriptions: Vec<Description>,
    /// The scroll position and the heights of the list. The list draws only the visible
    /// changes, because a change can have many parts.
    rows: ListState,
    plan: ChangePlan,
    editor: Entity<EditorState>,
    /// Explains that the text of the commands is not complete.
    note: Option<String>,
    /// The number of changes that the server performed since the sheet opened.
    applied: usize,
    /// Whether the server performed a known part of the next change too.
    has_part: bool,
    /// The changes that restore the earlier content, or `None` if Yorozu cannot
    /// restore it completely. They also reverse the part of a change.
    undo: Option<Vec<S::Change>>,
    /// What the server reported although it performed all changes.
    warning: Option<SharedString>,
    /// The focus of the button that closes the sheet, and of the button that sends the
    /// changes.
    focus: [FocusHandle; 2],
    state: State,
    _subscription: Subscription,
}

/// Returns the start of the commands, and an explanation if the text is not complete.
fn excerpt(commands: &[String], kind: StoreKind) -> (String, Option<String>) {
    let mut is_cut = false;
    let shown: Vec<String> = commands
        .iter()
        .take(SHOWN_CHANGES)
        .map(
            |command| match command.char_indices().nth(SHOWN_CHARACTERS) {
                Some((end, _)) => {
                    is_cut = true;
                    format!("{}…", &command[..end])
                }
                None => command.clone(),
            },
        )
        .collect();
    let note = if commands.len() > SHOWN_CHANGES {
        let count = format::count(commands.len(), "command");
        Some(format!("The text shows {SHOWN_CHANGES} of {count}."))
    } else {
        is_cut.then(|| "The text shows only the start of long commands.".to_owned())
    };
    (script(&shown, kind), note)
}

/// Writes the commands as one text for a console.
fn script(commands: &[String], kind: StoreKind) -> String {
    let (end, space) = match kind {
        // A command has only one line.
        StoreKind::Redis => ("", "\n"),
        StoreKind::MongoDb | StoreKind::Neo4j | StoreKind::Search => ("", "\n\n"),
        // The console finds the end of a statement only with a semicolon.
        StoreKind::DynamoDb | StoreKind::Cassandra => (";", "\n\n"),
    };
    let text = commands.join(&format!("{end}{space}"));
    if text.is_empty() {
        return text;
    }
    text + end
}

fn show<S: Subject>(
    request: Request<S>,
    direction: Direction,
    report: Report,
    window: &mut Window,
    cx: &mut App,
) {
    if request.changes.is_empty() {
        return;
    }
    let plan = match request.subject.plan(&request.store, &request.changes) {
        Ok(plan) => plan,
        Err(error) => {
            notices::show_error("Cannot apply the changes", error.to_string(), window, cx);
            return;
        }
    };
    let count = format::count(request.changes.len(), "change");
    let place = place_in_sentence(request.subject.place());
    let title = SharedString::from(match direction {
        Direction::Apply => format!("{count} in {place}"),
        Direction::Undo => format!("Undo {count} in {place}"),
    });
    let kind = request.store.kind();
    let (text, note) = excerpt(&plan.commands, kind);
    let editor = cx.new(|cx| {
        let editor = EditorState::new(window, cx)
            .line_number(false)
            .default_value(text);
        match kind {
            StoreKind::MongoDb => editor.language("javascript"),
            StoreKind::Search => editor.language(highlight::SEARCH),
            StoreKind::DynamoDb => editor.language(highlight::PARTIQL),
            StoreKind::Cassandra => editor.language(highlight::CQL),
            StoreKind::Redis | StoreKind::Neo4j => editor,
        }
    });
    if highlight::is_own_language(kind) {
        editor.update(cx, |editor, cx| {
            editor.set_highlighter_factory(highlight::factory(), cx);
        });
    }
    let review = cx.new(|cx| Review {
        direction,
        report,
        dialog: None,
        descriptions: describe(&request),
        rows: ListState::new(
            row_count(request.changes.len()),
            ListAlignment::Top,
            px(LIST_OVERDRAW),
        ),
        plan,
        editor,
        note,
        applied: 0,
        has_part: false,
        undo: Some(Vec::new()),
        warning: None,
        focus: [cx.focus_handle(), cx.focus_handle()],
        state: State::Idle,
        // The protection of the connection can end or start while the sheet is open.
        _subscription: cx.observe(&request.connections, |_, _, cx| cx.notify()),
        request,
    });
    let sheet = review.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, cx| {
        let closed = sheet.clone();
        keep_open(dialog, &sheet, Review::is_running, cx)
            .title(title.clone())
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            // A click beside the sheet is easy to do by accident.
            .overlay_closable(false)
            // The library calls the function for the Return key while no button has the
            // focus.
            .on_ok(|_, _, _| false)
            .on_close(move |_, window, cx| {
                closed.update(cx, |review, cx| review.offer_undo(window, cx));
            })
            .child(sheet.clone())
    });
    let focus = review.update(cx, |review, _| {
        review.dialog = Some(dialog);
        review.focus[1].clone()
    });
    focus.focus(window, cx);
}

/// Returns the number of rows for a number of changes. One row counts the changes that the
/// list does not show.
fn row_count(changes: usize) -> usize {
    changes.min(SHOWN_CHANGES + 1)
}

fn describe<S: Subject>(request: &Request<S>) -> Vec<Description> {
    let changes = request.changes.iter().take(SHOWN_CHANGES);
    changes
        .map(|change| request.subject.describe(change))
        .collect()
}

impl<S: Subject> Review<S> {
    fn is_running(&self) -> bool {
        matches!(self.state, State::Running(_))
    }

    /// Returns what Yorozu knows about the changes after a failure.
    fn end(&self) -> Option<End> {
        match &self.state {
            State::Failed(failure) => Some(failure.end),
            _ => None,
        }
    }

    /// Returns whether the sheet can send its changes. After an unclear end, the user looks at
    /// the content first, and opens the sheet again. Only the sheet has the changes of a
    /// reversal, so they stay possible.
    fn can_send(&self) -> bool {
        match self.end() {
            Some(End::Incomplete) => false,
            Some(End::Unclear) => self.direction == Direction::Undo,
            Some(End::Refused) | None => true,
        }
    }

    /// Explains what happens if the app quits while the server receives the changes.
    fn describe_work(&self) -> String {
        let count = format::count(self.request.changes.len(), "change");
        let place = place_in_sentence(self.request.subject.place());
        let work = match self.direction {
            Direction::Apply => format!("Yorozu is applying {count} to {place}."),
            Direction::Undo => format!("Yorozu is reverting {count} in {place}."),
        };
        let result = if self.plan.is_atomic {
            "the server can have all changes or none"
        } else {
            "the server can have only some of the changes"
        };
        format!("{work} If the window closes before the end, {result}.")
    }

    fn perform(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() || !self.can_send() || self.request.changes.is_empty() {
            return;
        }
        let control = Control::default();
        self.state = State::Running(control.clone());
        self.rows.remeasure();
        (self.report)(ReviewEvent::Working(Some(self.describe_work())), window, cx);
        let (request, is_atomic) = (self.request.clone(), self.plan.is_atomic);
        let running = cx.background_spawn(async move { send(&request, is_atomic, &control) });
        // The task keeps the sheet, so the owner learns the result in every case. An owner
        // with changes that the server has would send them again.
        let review = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let outcome = running.await;
            // The window can be closed.
            let _ = cx.update(|window, cx| {
                review.update(cx, |this, cx| this.finish(outcome, window, cx));
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows the result of an attempt, or closes the sheet after the last change.
    fn finish(&mut self, outcome: Outcome<S::Change>, window: &mut Window, cx: &mut Context<Self>) {
        let Outcome { report, conflicts } = outcome;
        let count = self.request.changes.len();
        let applied = report.applied.min(count);
        let end = report.failure.as_ref().filter(|_| applied < count);
        let end = end.map_or(End::Refused, End::of);
        self.state = State::Idle;
        (self.report)(ReviewEvent::Working(None), window, cx);
        let event = match self.direction {
            Direction::Apply if end == End::Incomplete && self.plan.is_atomic => {
                Some(ReviewEvent::Incomplete(count))
            }
            // The server stopped during the change after the last complete one.
            Direction::Apply if end == End::Incomplete => {
                Some(ReviewEvent::Incomplete(applied + 1))
            }
            Direction::Apply if applied > 0 => Some(ReviewEvent::Applied(applied)),
            Direction::Undo if applied > 0 || end != End::Refused => Some(ReviewEvent::Reverted),
            _ => None,
        };
        let has_part = end == End::Incomplete && report.undo.len() > applied;
        if applied > 0 || has_part {
            self.applied += applied;
            self.has_part = has_part;
            self.undo = match self.undo.take() {
                // The latest changes go back first.
                Some(earlier) if !report.undo.is_empty() => {
                    Some(report.undo.into_iter().chain(earlier).collect())
                }
                _ => None,
            };
            self.request.changes.drain(..applied);
        }
        if let Some(event) = event {
            (self.report)(event, window, cx);
        }
        if self.direction == Direction::Apply && end == End::Unclear {
            (self.report)(ReviewEvent::Applied(0), window, cx);
        }
        let error = match report.failure {
            Some(error) if applied < count => error,
            // The server has all changes, so the error is only a warning.
            warning => {
                self.warning = warning.map(|error| error.to_string().into());
                self.close(window, cx);
                return;
            }
        };
        // The list does not show the changes that the server performed.
        let row = |position: usize| position.checked_sub(applied);
        let conflicts: Vec<Conflict> = conflicts
            .into_iter()
            .filter_map(|conflict| {
                Some(Conflict {
                    position: row(conflict.position)?,
                    ..conflict
                })
            })
            .collect();
        // Another error can occur during a change that the server did not receive.
        let has_cause = is_refusal(&error) || end == End::Incomplete;
        let position = report.refused.filter(|_| has_cause).and_then(row);
        let problem = position.or(conflicts.first().map(|conflict| conflict.position));
        self.state = State::Failed(Failure {
            message: error.to_string().into(),
            position,
            conflicts,
            end,
        });
        if applied > 0 {
            self.show_remaining(window, cx);
        } else {
            // The present content after a conflict changes the heights.
            self.rows.remeasure();
        }
        if let Some(row) = problem {
            self.rows.scroll_to(ListOffset {
                item_ix: row.min(SHOWN_CHANGES),
                offset_in_item: px(0.),
            });
        }
        if end != End::Refused {
            // The Return key must not send the changes again.
            self.focus[0].focus(window, cx);
        }
        cx.notify();
    }

    /// Shows only the changes that the server does not have.
    fn show_remaining(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.descriptions = describe(&self.request);
        self.rows.reset(row_count(self.request.changes.len()));
        let store = &self.request.store;
        // The server accepted the plan with all changes, so the plan for a part is valid.
        self.plan = self
            .request
            .subject
            .plan(store, &self.request.changes)
            .unwrap_or_default();
        let (text, note) = excerpt(&self.plan.commands, store.kind());
        self.note = note;
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
        self.offer_undo(window, cx);
    }

    /// Tells how many changes the server performed, and offers to undo them.
    fn offer_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The library and the buttons can both close the sheet.
        let applied = std::mem::take(&mut self.applied);
        let has_part = std::mem::take(&mut self.has_part);
        let count = match (applied, has_part) {
            (0, false) => return,
            (0, true) => "a part of a change".to_owned(),
            (_, false) => format::count(applied, "change"),
            (_, true) => {
                let count = format::count(applied, "change");
                format!("{count} and a part of another one")
            }
        };
        let warning = self.warning.take();
        let needs_attention = warning.is_some();
        let message = warning.unwrap_or_default();
        if self.direction == Direction::Undo {
            let title = format!("Reverted {count}");
            notices::report_changes(title, message, needs_attention, None, window, cx);
            return;
        }
        let title = format!("Applied {count}");
        let Some(undo) = self.undo_request() else {
            let message = format!("{message}\n{NO_UNDO}");
            let message = message.trim_start().to_owned();
            notices::report_changes(title, message, needs_attention, None, window, cx);
            return;
        };
        let report = self.report.clone();
        let open = move |window: &mut Window, cx: &mut App| {
            show(undo.clone(), Direction::Undo, report.clone(), window, cx);
        };
        let open = Some(Rc::new(open) as _);
        notices::report_changes(title, message, needs_attention, open, window, cx);
    }

    /// Returns the changes that restore the earlier content.
    fn undo_request(&self) -> Option<Request<S>> {
        let undo = self.undo.clone().filter(|undo| !undo.is_empty())?;
        Some(Request {
            changes: undo,
            ..self.request.clone()
        })
    }

    /// Shows the changes that restore the earlier content instead of the remaining ones.
    fn review_undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.undo_request() else {
            return;
        };
        // The new sheet replaces the offer.
        self.applied = 0;
        self.has_part = false;
        self.close(window, cx);
        let report = self.report.clone();
        window.defer(cx, move |window, cx| {
            show(undo, Direction::Undo, report, window, cx);
        });
    }

    /// Removes the changes after a question.
    fn ask_to_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = format::count(self.request.changes.len(), "change");
        let explanation = if self.end() == Some(End::Unclear) {
            "Yorozu removes the changes from the tab. The server possibly has them already, and \
             Yorozu does not revert them there."
        } else {
            // The server can have them from an earlier attempt without an answer.
            "Yorozu removes the changes from the tab, and does not send them to the server."
        };
        let review = cx.weak_entity();
        Dialog::new(format!("Discard {count}?"), "Discard")
            .dangerous()
            .confirm(
                explanation,
                move |window, cx| {
                    let _ = review.update(cx, |review, cx| {
                        (review.report)(ReviewEvent::Discarded, window, cx);
                        review.close(window, cx);
                    });
                },
                window,
                cx,
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_runs_the_text_of_the_commands() {
        let commands = ["DELETE a", "DELETE b"].map(str::to_owned);
        for (kind, text) in [
            (StoreKind::DynamoDb, "DELETE a;\n\nDELETE b;"),
            (StoreKind::Cassandra, "DELETE a;\n\nDELETE b;"),
            (StoreKind::MongoDb, "DELETE a\n\nDELETE b"),
            (StoreKind::Redis, "DELETE a\nDELETE b"),
        ] {
            assert_eq!(script(&commands, kind), text);
            assert_eq!(script(&[], kind), "");
        }
    }

    #[test]
    fn the_text_of_the_commands_has_a_limit() {
        let commands = vec!["DEL a".to_owned(), "DEL b".to_owned()];
        let (text, note) = excerpt(&commands, StoreKind::Redis);
        assert_eq!((text.as_str(), note), ("DEL a\nDEL b", None));
        let (text, note) = excerpt(&vec!["é".to_owned(); 1_200], StoreKind::Neo4j);
        assert_eq!(text.matches('é').count(), SHOWN_CHANGES);
        assert_eq!(note.unwrap(), "The text shows 300 of 1,200 commands.");
        let (text, note) = excerpt(&["é".repeat(30_000)], StoreKind::MongoDb);
        assert_eq!(text.chars().count(), SHOWN_CHARACTERS + 1);
        assert!(note.unwrap().contains("long commands"));
    }
}
