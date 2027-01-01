//! The sheet that shows the statements before the database runs them.

use std::{rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window,
    component::{
        ActiveTheme as _, Sizable as _, StyledExt as _, WindowExt as _,
        alert::{Alert, AlertVariant},
        button::{Button, ButtonVariants as _},
        dialog::{DialogEntrance, DialogId},
        h_flex,
        input::EditorState,
        tab::{Tab, TabBar},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use yorozu_core::{
    CellChange, Change, ChangeKind, ChangeSet, Comparison, Condition, Connection, Control, Error,
    Filter, RowChange, TableName, TableQuery, TableStructure, Test, Value,
};
use yorozu_sql::{FormatOptions, format as format_sql};

use super::{TableTab, edits};
use crate::{
    assets::IconName,
    format,
    model::{ConnectionId, Connections},
    theme::{BODY, CAPTION, pending_color},
    ui::{
        dialogs::{keep_open, protection, review_height},
        elements::{alert, caption, code_editor, readable, tag},
        grid::cell_text,
        notices,
    },
};

const WIDTH: f32 = 760.;
const HEIGHT: f32 = 420.;
const LIST_WIDTH: f32 = 300.;
/// The sheet shows the first changes only. The database still runs all of them.
const SHOWN_CHANGES: usize = 300;

/// What the button of the sheet does.
#[derive(Clone)]
enum Subject {
    Apply(Box<ChangeSet>),
    /// Reverts changes that the database has.
    Undo(Vec<Change>),
}

enum State {
    Idle,
    Running(Control),
    Failed(Failure),
}

struct Failure {
    message: SharedString,
    /// The position of the change that failed.
    index: Option<usize>,
    /// The present row of the change that failed.
    current: Option<Current>,
}

/// What the database has in place of a changed row.
#[derive(Debug, PartialEq)]
enum Current {
    Row(Vec<(String, Value)>),
    /// Another user deleted the row, or changed its key.
    Missing,
    /// The database did not answer. The value is the reason.
    Unknown(SharedString),
}

impl Current {
    /// Returns the present value of a column.
    fn value(&self, column: &str) -> Option<&Value> {
        let Self::Row(values) = self else {
            return None;
        };
        let mut values = values.iter();
        values
            .find(|(name, _)| name == column)
            .map(|(_, value)| value)
    }

    /// Explains why there are no present values.
    fn problem(&self) -> Option<SharedString> {
        match self {
            Self::Row(_) => None,
            Self::Missing => Some("The database does not have this row any more.".into()),
            Self::Unknown(reason) => {
                Some(format!("Yorozu could not read the present row: {reason}").into())
            }
        }
    }
}

impl Failure {
    fn new(error: &Error) -> Self {
        Self {
            message: error.to_string().into(),
            index: match error {
                Error::UnexpectedRowCount { index, .. } => Some(*index),
                _ => None,
            },
            current: None,
        }
    }
}

pub(super) struct Review {
    tab: WeakEntity<TableTab>,
    /// The dialog that shows the sheet.
    dialog: Option<DialogId>,
    connections: Entity<Connections>,
    id: ConnectionId,
    connection: Arc<Connection>,
    table: TableName,
    subject: Subject,
    /// The number of changes.
    count: usize,
    changes: Vec<RowChange>,
    /// The other tables that the database changes too.
    side_effects: Vec<SharedString>,
    /// The statements that run, and the statements that would revert them.
    texts: [SharedString; 2],
    shows_undo: bool,
    editor: Entity<EditorState>,
    /// The focus of the button that closes the sheet, and of the button that
    /// runs the statements.
    focus: [FocusHandle; 2],
    state: State,
    _subscription: Subscription,
}

/// Writes the statements for the screen.
fn script(connection: &Connection, statements: impl ExactSizeIterator<Item = String>) -> String {
    let hidden = statements.len().saturating_sub(SHOWN_CHANGES);
    let dialect = connection.engine().dialect();
    let options = FormatOptions::default();
    let mut text = statements
        .take(SHOWN_CHANGES)
        .map(|statement| format!("{};", format_sql(dialect, &statement, &options).trim_end()))
        .collect::<Vec<_>>()
        .join("\n\n");
    if hidden > 0 {
        text.push_str(&format!(
            "\n\n-- {} more",
            format::count(hidden, "statement")
        ));
    }
    text
}

impl TableTab {
    /// Shows the changes before they run.
    pub fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settle_field(window, cx) {
            return;
        }
        let Some(changes) = self.pending().cloned() else {
            return;
        };
        let title = edits::describe(&changes.table().name, changes.summary());
        // A table can have several references to the changed rows.
        let mut side_effects: Vec<SharedString> = Vec::new();
        for key in changes.side_effects() {
            let name = SharedString::from(key.table.name.clone());
            if !side_effects.contains(&name) {
                side_effects.push(name);
            }
        }
        let texts = [
            script(&self.connection, self.statements().into_iter()).into(),
            script(&self.connection, changes.undo_preview().into_iter()).into(),
        ];
        let count = edits::total(changes.summary());
        let rows = changes.row_changes();
        let table = changes.table().name.clone();
        let subject = Subject::Apply(Box::new(changes));
        self.open_review(
            title,
            table,
            subject,
            (count, rows),
            side_effects,
            texts,
            window,
            cx,
        );
    }

    /// Shows the statements that revert changes of the database.
    fn review_undo(
        &mut self,
        table: TableName,
        changes: Vec<Change>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settle_field(window, cx) {
            return;
        }
        let count = changes.len();
        let title = format!("Undo {} in {}", format::count(count, "change"), table.name);
        let statements = changes.iter().map(|change| change.text.clone());
        let texts = [
            script(&self.connection, statements).into(),
            SharedString::default(),
        ];
        let subject = Subject::Undo(changes);
        let rows = (count, Vec::new());
        self.open_review(title, table, subject, rows, Vec::new(), texts, window, cx);
    }

    #[allow(clippy::too_many_arguments, reason = "both sheets share the function")]
    fn open_review(
        &mut self,
        title: String,
        table: TableName,
        subject: Subject,
        (count, changes): (usize, Vec<RowChange>),
        side_effects: Vec<SharedString>,
        texts: [SharedString; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(false)
                .default_value(texts[0].clone())
        });
        let tab = cx.weak_entity();
        let (connections, connection) = (self.connections.clone(), self.connection.clone());
        let id = self.id.clone();
        let review = cx.new(|cx| Review {
            tab,
            dialog: None,
            _subscription: cx.observe(&connections, |_, _, cx| cx.notify()),
            connections,
            id,
            connection,
            table,
            subject,
            count,
            changes,
            side_effects,
            texts,
            shows_undo: false,
            editor,
            focus: [cx.focus_handle(), cx.focus_handle()],
            state: State::Idle,
        });
        // Return does not start an operation that Yorozu cannot undo.
        let first = {
            let review = review.read(cx);
            review.focus[usize::from(review.side_effects.is_empty())].clone()
        };
        let title = SharedString::from(title);
        let sheet = review.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, cx| {
            keep_open(dialog, &sheet, Review::is_running, cx)
                .title(title.clone())
                .w(px(WIDTH))
                .entrance(DialogEntrance::FadeSlide)
                // A click beside the sheet is easy to do by accident.
                .overlay_closable(false)
                // The library calls this for the Return key while no button has
                // the focus.
                .on_ok(|_, _, _| false)
                .child(sheet.clone())
        });
        review.update(cx, |review, _| review.dialog = Some(dialog));
        first.focus(window, cx);
    }
}

/// Runs the statements, and returns those that revert them.
fn run(
    connection: &Connection,
    subject: &Subject,
    control: &Control,
) -> Result<Option<Vec<Change>>, Failure> {
    let session = connection.main();
    match subject {
        Subject::Apply(changes) => session
            .apply_changes(changes, control)
            .map(|applied| applied.undo)
            .map_err(|error| {
                let mut failure = Failure::new(&error);
                let row = failure
                    .index
                    .and_then(|index| changes.row_changes().into_iter().nth(index));
                failure.current =
                    row.and_then(|row| find_current(connection, changes.table(), &row, control));
                failure
            }),
        Subject::Undo(changes) => session
            .apply(changes.clone(), control)
            .map(|()| None)
            .map_err(|error| Failure::new(&error)),
    }
}

/// Finds the row that another user changed. A new row has no key, so the
/// function returns `None`.
fn find_current(
    connection: &Connection,
    table: &TableStructure,
    change: &RowChange,
    control: &Control,
) -> Option<Current> {
    if change.key.is_empty() {
        return None;
    }
    let row = read_row(connection, table, &change.key, control);
    Some(match row {
        Ok(Some(row)) => Current::Row(row),
        Ok(None) => Current::Missing,
        Err(error) => Current::Unknown(error.to_string().into()),
    })
}

/// Reads the row with a key. Returns `None` if the table has no such row.
fn read_row(
    connection: &Connection,
    table: &TableStructure,
    key: &[(String, Value)],
    control: &Control,
) -> Result<Option<Vec<(String, Value)>>, Error> {
    let conditions = key
        .iter()
        .map(|(column, value)| Condition {
            column: column.clone(),
            test: Test::Compare(Comparison::Equal, value.clone()),
        })
        .collect();
    let query = TableQuery {
        filter: Filter {
            conditions,
            sql: None,
        },
        order: Vec::new(),
        page_size: 1,
    };
    let page = connection.main().table_page(table, &query, None, control)?;
    let names = page.columns.into_iter().map(|column| column.name);
    let row = page.rows.into_iter().next();
    Ok(row.map(|row| names.zip(row).collect()))
}

impl Review {
    fn is_running(&self) -> bool {
        matches!(self.state, State::Running(_))
    }

    fn perform(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        let control = Control::default();
        self.state = State::Running(control.clone());
        self.tell_tab(Some(self.describe_work()), cx);
        let (subject, connection) = (self.subject.clone(), self.connection.clone());
        let running = cx.background_spawn(async move { run(&connection, &subject, &control) });
        // The task keeps the sheet, so the tab learns the result in every case. A
        // tab with changes that the database has would apply them again.
        let review = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let result = running.await;
            // The window can be closed.
            let _ = cx.update(|window, cx| {
                review.update(cx, |this, cx| {
                    this.tell_tab(None, cx);
                    match result {
                        Ok(undo) => this.finish(undo, window, cx),
                        Err(failure) => {
                            this.state = State::Failed(failure);
                            cx.notify();
                        }
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// Explains what happens if the app quits while the statements run.
    fn describe_work(&self) -> String {
        let count = format::count(self.count, "change");
        let table = &self.table.name;
        match self.subject {
            Subject::Apply(_) => format!(
                "Yorozu is applying {count} to {table}. If the window closes before the end, the \
                 database discards them."
            ),
            Subject::Undo(_) => format!(
                "Yorozu is reverting {count} in {table}. If the window closes before the end, \
                 the database keeps them."
            ),
        }
    }

    /// Tells the tab whether the statements run, because the window asks the tab
    /// before it closes.
    fn tell_tab(&self, work: Option<String>, cx: &mut Context<Self>) {
        let _ = self.tab.update(cx, |tab, cx| tab.set_writing(work, cx));
    }

    /// Closes the sheet, and offers to revert the changes.
    fn finish(&mut self, undo: Option<Vec<Change>>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
        let (tab, table) = (self.tab.clone(), self.table.clone());
        let count = format::count(self.count, "change");
        let is_apply = matches!(self.subject, Subject::Apply(_));
        let _ = tab.update(cx, |tab, cx| {
            if is_apply {
                tab.finish_changes(&table, window, cx);
            } else {
                tab.reload(window, cx);
            }
        });
        let title = if is_apply {
            format!("Applied {count}")
        } else {
            format!("Reverted {count}")
        };
        let message = if is_apply && undo.is_none() {
            "Yorozu cannot undo them, because it does not find all changed rows again."
        } else {
            ""
        };
        let undo = undo.map(|undo| {
            let open = move |window: &mut Window, cx: &mut App| {
                let _ = tab.update(cx, |tab, cx| {
                    tab.review_undo(table.clone(), undo.clone(), window, cx);
                });
            };
            Rc::new(open) as _
        });
        notices::report_changes(title, message, false, undo, window, cx);
    }

    fn show_undo(&mut self, shows_undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.shows_undo = shows_undo;
        let text = self.texts[usize::from(shows_undo)].clone();
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
        cx.notify();
    }

    fn render_change(&self, index: usize, change: &RowChange, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (label, color) = match change.kind {
            ChangeKind::Insert => ("Add", theme.green),
            ChangeKind::Update => ("Update", pending_color(cx)),
            ChangeKind::Delete => ("Delete", theme.red),
        };
        let key = change
            .key
            .iter()
            .map(|(column, value)| format!("{column} {}", cell_text(value)))
            .collect::<Vec<_>>()
            .join(", ");
        let title = if change.kind == ChangeKind::Insert {
            "New row".to_owned()
        } else {
            key
        };
        let failure = match &self.state {
            State::Failed(failure) if failure.index == Some(index) => Some(failure),
            _ => None,
        };
        let cells = change
            .cells
            .iter()
            // The new row shows only the values of the user.
            .filter(|cell| change.kind != ChangeKind::Insert || cell.after.is_some())
            .enumerate()
            .map(|(index, cell)| render_cell(index, change.kind, cell, failure, cx));
        v_flex()
            .id(("change", index))
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .when(failure.is_some(), |this| this.bg(theme.red.opacity(0.07)))
            .child(
                h_flex()
                    .gap_2()
                    .text_size(BODY)
                    .child(tag(label, color))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_medium()
                            .child(readable(title)),
                    ),
            )
            .when(
                change.kind != ChangeKind::Delete || failure.is_some(),
                |this| this.children(cells),
            )
            .children(
                failure
                    .and_then(|failure| failure.current.as_ref()?.problem())
                    .map(|problem| {
                        div()
                            .text_size(CAPTION)
                            .text_color(theme.red)
                            .child(readable(problem))
                    }),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &App) -> AnyElement {
        let hidden = self.changes.len().saturating_sub(SHOWN_CHANGES);
        let rows = self
            .changes
            .iter()
            .take(SHOWN_CHANGES)
            .enumerate()
            .map(|(index, change)| self.render_change(index, change, cx));
        div()
            .id("changes")
            .flex_none()
            .w(px(LIST_WIDTH))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(cx.theme().border)
            .children(rows)
            .when(hidden > 0, |this| {
                this.child(
                    caption(format!("and {}", format::count(hidden, "more change")), cx).p_3(),
                )
            })
            .into_any_element()
    }

    fn render_sql(&self, cx: &mut Context<Self>) -> AnyElement {
        // The text is empty if Yorozu cannot undo the changes.
        let has_undo = !self.texts[1].is_empty();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(has_undo, |this| {
                this.child(
                    h_flex().flex_none().px_3().pt_2().child(
                        TabBar::new("direction")
                            .segmented()
                            .small()
                            .selected_index(usize::from(self.shows_undo))
                            .on_click(cx.listener(|this, index: &usize, window, cx| {
                                this.show_undo(*index == 1, window, cx);
                            }))
                            .child(Tab::new().label("To apply"))
                            .child(Tab::new().label("To undo")),
                    ),
                )
            })
            .child(
                div().flex_1().min_h_0().child(
                    code_editor(&self.editor)
                        .readonly(true)
                        .appearance(false)
                        .aria_label("Statements"),
                ),
            )
            .into_any_element()
    }

    /// Returns the states that the user has to know before the statements run.
    fn render_warnings(&self, is_protected: bool) -> Vec<Alert> {
        let mut warnings = Vec::new();
        if let State::Failed(failure) = &self.state {
            warnings.push(alert(
                "failure",
                IconName::CircleAlert,
                AlertVariant::Error,
                failure.message.clone(),
            ));
        }
        if is_protected {
            let text = "This connection is protected. Allow changes before you apply them.";
            let icon = IconName::Lock;
            warnings.push(alert("protected", icon, AlertVariant::Warning, text));
        }
        if !self.side_effects.is_empty() {
            let text = format!(
                "The database also changes rows of {}. Yorozu cannot undo that.",
                self.side_effects.join(", ")
            );
            let icon = IconName::TriangleAlert;
            warnings.push(alert("side-effects", icon, AlertVariant::Warning, text));
        }
        warnings
    }

    fn render_buttons(&self, is_protected: bool, cx: &mut Context<Self>) -> AnyElement {
        let count = format::count(self.count, "change");
        let label = match &self.subject {
            Subject::Apply(_) => format!("Apply {count}"),
            Subject::Undo(_) => format!("Undo {count}"),
        };
        let (close, perform) = match &self.state {
            State::Running(control) => {
                let control = control.clone();
                let stop = Button::new("stop-changes")
                    .outline()
                    .label("Stop")
                    .on_click(move |_, _, _| control.cancel());
                let perform = Button::new("apply-changes")
                    .primary()
                    .label(label)
                    .loading(true);
                (stop, perform)
            }
            State::Idle | State::Failed(_) => {
                let cancel = Button::new("cancel-changes")
                    .outline()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx));
                let perform = if is_protected {
                    Button::new("allow-changes")
                        .primary()
                        .icon(IconName::LockOpen)
                        .label("Allow changes…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            protection::allow_changes(&this.connections, &this.id, window, cx);
                        }))
                } else {
                    Button::new("apply-changes")
                        .primary()
                        .label(label)
                        .on_click(cx.listener(|this, _, window, cx| this.perform(window, cx)))
                };
                (cancel, perform)
            }
        };
        h_flex()
            .justify_end()
            .gap_2()
            .child(close.track_focus(&self.focus[0]))
            .child(perform.track_focus(&self.focus[1]))
            .into_any_element()
    }
}

/// Shows the old and the new value of a cell. After a failure, it also shows
/// the value that the database has now. VoiceOver reads the two values with the same words as in
/// the review of the other databases.
fn render_cell(
    index: usize,
    kind: ChangeKind,
    cell: &CellChange,
    failure: Option<&Failure>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let text = |value: &Option<Value>| value.as_ref().map(cell_text);
    let (before, after) = (text(&cell.before), text(&cell.after));
    let mut label = cell.column.clone();
    for (word, value) in [("before", &before), ("after", &after)] {
        if let Some(value) = value {
            label.push_str(&format!(", {word}: {value}"));
        }
    }
    let current = failure
        .and_then(|failure| failure.current.as_ref()?.value(&cell.column))
        .filter(|value| Some(*value) != cell.before.as_ref());
    v_flex()
        .id(("cell", index))
        .text_size(CAPTION)
        .child(
            h_flex()
                .id("values")
                .role(Role::Label)
                .aria_label(label)
                .gap_1p5()
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(cell.column.clone()),
                )
                .children(before.map(|value| {
                    div()
                        .min_w_0()
                        .truncate()
                        .when(kind == ChangeKind::Update, |this| {
                            this.text_color(theme.muted_foreground).line_through()
                        })
                        .child(value)
                }))
                .when(kind == ChangeKind::Update, |this| this.child("→"))
                .children(after.map(|value| div().min_w_0().truncate().child(value))),
        )
        .children(current.map(|value| {
            div()
                .truncate()
                .text_color(theme.red)
                .child(readable(format!(
                    "The database has {} now.",
                    cell_text(value)
                )))
        }))
        .into_any_element()
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_protected = !self.connection.allows_changes();
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .h(review_height(HEIGHT, window))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .overflow_hidden()
                    .children(self.render_warnings(is_protected))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_h_0()
                            .items_start()
                            .when(!self.changes.is_empty(), |this| {
                                this.child(self.render_list(cx))
                            })
                            .child(self.render_sql(cx)),
                    ),
            )
            .child(self.render_buttons(is_protected, cx))
    }
}

#[cfg(test)]
mod tests {
    use yorozu_core::{Password, Profile, Target};

    use super::*;

    /// Creates an empty database.
    fn connect(file: &std::path::Path) -> Connection {
        std::fs::write(file, "").unwrap();
        let profile = Profile::new(Target::Sqlite(file.to_owned()));
        Connection::open(profile, Password::none(), &Control::default()).unwrap()
    }

    fn execute(connection: &Connection, sql: &str) {
        let change = Change {
            text: sql.to_owned(),
            expected_rows: None,
        };
        let session = connection.main();
        session.apply(vec![change], &Control::default()).unwrap();
    }

    /// Applies a change after another user ran `sql`, and returns the failure.
    fn fail_after(sql: &str) -> Failure {
        let folder = tempfile::tempdir().unwrap();
        let connection = connect(&folder.path().join("shop.db"));
        execute(
            &connection,
            "CREATE TABLE t (id INTEGER PRIMARY KEY, n INT)",
        );
        execute(&connection, "INSERT INTO t VALUES (1, 10)");
        let name = TableName {
            schema: "main".to_owned(),
            name: "t".to_owned(),
        };
        let control = Control::default();
        let table = connection.main().table(&name, &control).unwrap();
        let mut changes = ChangeSet::new(connection.engine(), &table).unwrap();
        let row = vec![Value::Integer(1), Value::Integer(10)];
        changes.set(&row, 1, Value::Integer(11)).unwrap();
        execute(&connection, sql);
        let result = run(&connection, &Subject::Apply(Box::new(changes)), &control);
        result.err().unwrap()
    }

    #[test]
    fn a_failure_shows_the_present_row() {
        let failure = fail_after("UPDATE t SET n = 12");
        let current = failure.current.unwrap();
        assert_eq!(current.value("n"), Some(&Value::Integer(12)));
        assert_eq!(current.problem(), None);
        assert_eq!(fail_after("DELETE FROM t").current, Some(Current::Missing));
    }

    #[test]
    fn a_failed_read_is_not_a_missing_row() {
        let folder = tempfile::tempdir().unwrap();
        let connection = connect(&folder.path().join("shop.db"));
        execute(
            &connection,
            "CREATE TABLE t (id INTEGER PRIMARY KEY, n INT)",
        );
        let name = TableName {
            schema: "main".to_owned(),
            name: "t".to_owned(),
        };
        let control = Control::default();
        let table = connection.main().table(&name, &control).unwrap();
        execute(&connection, "DROP TABLE t");
        let mut change = RowChange {
            kind: ChangeKind::Update,
            key: vec![("id".to_owned(), Value::Integer(1))],
            cells: Vec::new(),
        };
        let current = find_current(&connection, &table, &change, &control).unwrap();
        let problem = current.problem().unwrap();
        assert!(problem.contains("no such table"), "{problem}");
        assert!(!problem.contains("any more"), "{problem}");
        // A new row has no present values.
        change.key.clear();
        assert_eq!(find_current(&connection, &table, &change, &control), None);
    }
}
