//! The sheet that reads a file into a table.

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, ParentElement as _, PathPromptOptions,
    SharedString, Subscription, WeakEntity, Window,
    component::{
        WindowExt as _,
        dialog::{DialogEntrance, DialogId},
    },
    px,
};
use yorozu_core::{
    CHANGE_SET_ROWS, Connection, Control, Error, Import, ImportCheck, ImportOptions, ImportedRows,
    TableStructure,
};

mod render;

use crate::{
    format,
    model::{ConnectionId, Connections},
    ui::{dialogs::keep_open, notices, table::TableTab},
};

const WIDTH: f32 = 760.;
/// The rows of the file that show what a column contains.
const EXAMPLE_ROWS: usize = 3;

/// The table that receives the rows.
pub struct Target {
    pub tab: WeakEntity<TableTab>,
    pub connections: Entity<Connections>,
    pub id: ConnectionId,
    pub connection: Arc<Connection>,
    pub table: Arc<TableStructure>,
}

/// The file with the present options.
struct Plan {
    options: ImportOptions,
    import: Import,
    /// The first values of each column of the file.
    examples: Vec<SharedString>,
}

/// The result of the comparison of the file with the table.
enum Check {
    Running(Control),
    Done(ImportCheck),
    Failed(SharedString),
}

enum Work {
    Idle,
    Running { control: Control, count: u64 },
    Failed(SharedString),
}

struct Sheet {
    /// The dialog that shows the sheet.
    dialog: Option<DialogId>,
    target: Target,
    path: PathBuf,
    plan: Plan,
    check: Check,
    work: Work,
    /// The focus of the button that closes the sheet, and of the button that
    /// starts the import.
    focus: [FocusHandle; 2],
    _subscription: Subscription,
}

/// Asks for a file, and shows how the table receives it. The user can change the table
/// while the panel for the file is open.
pub fn select_file(window: &mut Window, cx: &mut Context<TableTab>) {
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Import".into()),
    });
    cx.spawn_in(window, async move |tab, cx| {
        let Ok(Ok(Some(paths))) = selection.await else {
            return;
        };
        if let Some(path) = paths.into_iter().next() {
            let _ = tab.update_in(cx, |tab, window, cx| tab.import_file(path, window, cx));
        }
    })
    .detach();
}

/// Reports whether another dialog is open, and explains it. The dialog can review or
/// apply the changes that the rows would join.
fn is_blocked(window: &mut Window, cx: &mut App) -> bool {
    let is_blocked = window.has_active_dialog(cx);
    if is_blocked {
        notices::show_error(
            "Yorozu did not open the file",
            "Close the open dialog, and import the file again.",
            window,
            cx,
        );
    }
    is_blocked
}

/// Shows how the table receives a file.
pub fn read_file(target: Target, path: PathBuf, window: &mut Window, cx: &mut App) {
    if is_blocked(window, cx) {
        return;
    }
    window
        .spawn(cx, async move |cx| {
            let (connection, table) = (target.connection.clone(), target.table.clone());
            let file = path.clone();
            let reading = cx.background_spawn(async move {
                let options = ImportOptions::guess(&file, &table)?;
                read(&connection, &table, &file, options)
            });
            let plan = reading.await;
            let _ = cx.update(|window, cx| match plan {
                Ok(_) if is_blocked(window, cx) => {}
                Ok(plan) => open(target, path, plan, window, cx),
                Err(error) => {
                    notices::show_error(
                        "Yorozu cannot read the file",
                        error.to_string(),
                        window,
                        cx,
                    );
                }
            });
        })
        .detach();
}

/// Reads the start of a file. The function blocks.
fn read(
    connection: &Connection,
    table: &TableStructure,
    path: &std::path::Path,
    options: ImportOptions,
) -> Result<Plan, Error> {
    let import = Import::new(connection.engine(), table, path, options)?;
    let rows = import.preview(EXAMPLE_ROWS)?.rows;
    let examples = (0..import.columns().len())
        .map(|column| {
            let values: Vec<&str> = rows
                .iter()
                .filter_map(|row| row.get(column)?.as_deref())
                .filter(|value| !value.is_empty())
                .collect();
            values.join(", ").into()
        })
        .collect();
    Ok(Plan {
        options,
        import,
        examples,
    })
}

fn open(target: Target, path: PathBuf, plan: Plan, window: &mut Window, cx: &mut App) {
    let title = format!("Import into {}", target.table.name.name);
    let sheet = cx.new(|cx| {
        let mut sheet = Sheet {
            dialog: None,
            _subscription: cx.observe(&target.connections, |_, _, cx| cx.notify()),
            target,
            path,
            plan,
            check: Check::Running(Control::default()),
            work: Work::Idle,
            focus: [cx.focus_handle(), cx.focus_handle()],
        };
        sheet.check(window, cx);
        sheet
    });
    // The button for the import works only after the check.
    let first = sheet.read(cx).focus[0].clone();
    let title = SharedString::from(title);
    let content = sheet.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, cx| {
        keep_open(dialog, &content, Sheet::is_running, cx)
            .title(title.clone())
            .w(px(WIDTH))
            .entrance(DialogEntrance::FadeSlide)
            .overlay_closable(false)
            // The library calls this for the Return key while no button has the
            // focus.
            .on_ok(|_, _, _| false)
            .child(content.clone())
    });
    sheet.update(cx, |sheet, _| sheet.dialog = Some(dialog));
    first.focus(window, cx);
}

impl Sheet {
    fn is_running(&self) -> bool {
        matches!(self.work, Work::Running { .. })
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    /// Reads the file again with other options.
    fn set_options(
        &mut self,
        change: impl FnOnce(&mut ImportOptions),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut options = self.plan.options;
        change(&mut options);
        let (connection, table) = (self.target.connection.clone(), self.target.table.clone());
        let path = self.path.clone();
        let reading = cx.background_spawn(async move { read(&connection, &table, &path, options) });
        cx.spawn_in(window, async move |this, cx| {
            let plan = reading.await;
            let _ = this.update_in(cx, |this, window, cx| match plan {
                // Another check would hide the running import, and the user could
                // start it again.
                _ if this.is_running() => {}
                Ok(plan) => {
                    this.plan = plan;
                    this.check(window, cx);
                }
                Err(error) => {
                    this.plan.options = options;
                    this.check = Check::Failed(error.to_string().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn assign(
        &mut self,
        column: usize,
        target: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_running() {
            return;
        }
        self.plan.import.assign(column, target);
        self.check(window, cx);
    }

    /// Finds the values that do not fit the table.
    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Check::Running(control) = &self.check {
            control.cancel();
        }
        self.work = Work::Idle;
        let control = Control::default();
        self.check = Check::Running(control.clone());
        let import = self.plan.import.clone();
        let checked = import.clone();
        super::follow(
            move |on_progress| import.check(&control, on_progress),
            window,
            cx,
            |_, _| {},
            move |this, result, _, _| {
                // The user can have changed the assignment during the check.
                if this.plan.import != checked {
                    return;
                }
                this.check = match result {
                    Ok(check) => Check::Done(check),
                    // Another check follows.
                    Err(Error::Canceled) => return,
                    Err(error) => Check::Failed(error.to_string().into()),
                };
            },
        );
        cx.notify();
    }

    /// Returns the number of rows if all of them fit the table.
    fn ready_rows(&self) -> Option<u64> {
        match &self.check {
            Check::Done(check)
                if check.problem_count == 0
                    && check.rows > 0
                    && self.plan.import.targets().iter().any(Option::is_some) =>
            {
                Some(check.rows)
            }
            _ => None,
        }
    }

    /// Returns whether the user can review the rows with the other changes.
    fn is_small(rows: u64) -> bool {
        rows <= CHANGE_SET_ROWS as u64
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = self.ready_rows() else {
            return;
        };
        let control = Control::default();
        self.work = Work::Running {
            control: control.clone(),
            count: 0,
        };
        let table = &self.target.table.name.name;
        let work = format!(
            "Yorozu is importing rows into {table}. If the window closes before the end, the table \
             gets none of them."
        );
        self.tell_tab(Some(work), cx);
        if Self::is_small(rows) {
            self.add_to_changes(control, window, cx);
        } else {
            self.write(control, window, cx);
        }
        cx.notify();
    }

    fn add_to_changes(&self, control: Control, window: &Window, cx: &Context<Self>) {
        let import = self.plan.import.clone();
        super::follow(
            move |_| import.read_rows(&control),
            window,
            cx,
            |_, _| {},
            |this, result, window, cx| {
                this.tell_tab(None, cx);
                match result.and_then(|rows| this.add_rows(rows, window, cx)) {
                    Ok(count) => {
                        this.close(window, cx);
                        notices::inform(
                            format!("Added {} to the changes", format::count(count, "row")),
                            "The database gets them after the review.",
                            window,
                            cx,
                        );
                    }
                    Err(error) => this.fail(&error),
                }
            },
        );
    }

    /// Adds the rows to the present changes of the table, and returns their number.
    fn add_rows(
        &self,
        rows: ImportedRows,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<usize, Error> {
        let table = &self.target.table.name;
        self.target
            .tab
            .update(cx, |tab, cx| tab.add_rows(table, rows, window, cx))
            .unwrap_or(Err(Error::Closed))
    }

    /// Tells the tab whether the import runs, because the window asks the tab
    /// before it closes.
    fn tell_tab(&self, work: Option<String>, cx: &mut Context<Self>) {
        let _ = self
            .target
            .tab
            .update(cx, |tab, cx| tab.set_writing(work, cx));
    }

    fn write(&self, control: Control, window: &Window, cx: &Context<Self>) {
        let (import, connection) = (self.plan.import.clone(), self.target.connection.clone());
        // The task keeps the sheet, so the tab learns the result in every case.
        let sheet = cx.entity();
        super::follow(
            // The tab can read rows during the import, so the import has its own
            // session.
            move |on_progress| {
                let session = connection.open_session(&control)?;
                session.import(&import, &control, on_progress)
            },
            window,
            cx,
            |this, finished| {
                if let Work::Running { count, .. } = &mut this.work {
                    *count = finished;
                }
            },
            move |this, result, window, cx| {
                drop(sheet);
                this.tell_tab(None, cx);
                match result {
                    Ok(count) => {
                        this.close(window, cx);
                        let _ = this.target.tab.update(cx, |tab, cx| tab.reload(window, cx));
                        let title = format!("Imported {}", format::count(count as usize, "row"));
                        let table = this.target.table.name.name.clone();
                        notices::inform(
                            title,
                            format!("The table {table} has them now."),
                            window,
                            cx,
                        );
                    }
                    Err(error) => this.fail(&error),
                }
            },
        );
    }

    fn fail(&mut self, error: &Error) {
        self.work = match error {
            Error::Canceled => Work::Idle,
            error => Work::Failed(error.to_string().into()),
        };
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        // The window can close during the work.
        if let Work::Running { control, .. } = &self.work {
            control.cancel();
        }
        if let Check::Running(control) = &self.check {
            control.cancel();
        }
    }
}
