//! Commands, key bindings, and menus.

use gpui_kit::{
    Action, App, ClickEvent, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window, actions,
    component::input,
};
use serde::Deserialize;

use crate::ui::repeats;

/// The key context of the main window.
pub const WINDOW_CONTEXT: &str = "Yorozu";
/// The key context of the tree in the sidebar.
pub const TREE_CONTEXT: &str = "YorozuTree";
/// The key context of the rows of a table that the user can change.
pub const ROWS_CONTEXT: &str = "YorozuRows";
/// The key context of the field that changes a cell.
pub const CELL_CONTEXT: &str = "YorozuCell";
/// The key context of the field for a value with several lines.
pub const LINES_CONTEXT: &str = "YorozuLines";
/// The key context of the SQL editor and its results.
pub const SQL_CONTEXT: &str = "YorozuSql";

/// The website of the project.
pub const WEBSITE: &str = env!("CARGO_PKG_REPOSITORY");
/// The keys that show a tab by its position.
const TAB_KEYS: [&str; 6] = ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6"];

actions!(
    yorozu,
    [
        /// Shows the version of the app.
        About,
        /// Shows the settings.
        ShowSettings,
        /// Closes the app.
        Quit,
        /// Hides the window.
        Hide,
        /// Hides the windows of all other apps.
        HideOthers,
        /// Shows the windows of all apps.
        ShowAll,
        /// Opens the website of the project.
        OpenWebsite,
        /// Adds a connection.
        AddConnection,
        /// Opens a SQLite file.
        OpenFile,
        /// Opens an SQL editor.
        NewEditor,
        /// Opens a comparison.
        NewComparison,
        /// Closes the tab.
        CloseTab,
        /// Closes the window.
        CloseWindow,
        /// Moves the window to the Dock.
        Minimize,
        /// Resizes the window to fit the screen.
        Zoom,
        /// Shows the next tab.
        NextTab,
        /// Shows the previous tab.
        PreviousTab,
        /// Moves the keyboard focus to the search of the tab.
        Find,
        /// Moves the keyboard focus to the search field of the sidebar.
        FilterSidebar,
        /// Shows or hides the sidebar.
        ToggleSidebar,
        /// Shows or hides the values of the selected row.
        ToggleInspector,
        /// Makes the text larger.
        LargerText,
        /// Makes the text smaller.
        SmallerText,
        /// Selects the original size of the text.
        ResetTextSize,
        /// Reads the content of the tab again.
        Refresh,
        /// Shows all commands, tables, and connections.
        ShowCommands,
        /// Shows the statements that ran before.
        ShowHistory,
        /// Allows changes in a protected connection, or protects it again.
        ToggleProtection,
        /// Writes the rows of the tab to a file.
        Export,
        /// Reads rows from a file.
        Import,
        /// Shows the statements for the changes of the tab.
        ReviewChanges,
        /// Forgets the changes of the tab.
        DiscardChanges,
        /// Reverses the last change that is not in the database yet.
        UndoChange,
        /// Repeats the last reversed change.
        RedoChange,
        /// Adds a row.
        InsertRow,
        /// Adds a copy of the selected rows.
        DuplicateRows,
        /// Marks the selected rows for deletion.
        DeleteRows,
        /// Replaces the selected values with NULL.
        SetNull,
        /// Changes the selected cell.
        EditCell,
        /// Accepts the value of the field, and edits the next column.
        EditNextCell,
        /// Accepts the value of the field, and edits the previous column.
        EditPreviousCell,
        /// Accepts the value of the field.
        AcceptCell,
        /// Closes the field without a change.
        CancelCell,
        /// Shows the row that the selected cell refers to.
        FollowReference,
        /// Returns to the previous table of the trail.
        GoBack,
        /// Runs the statement at the cursor, or the selected statements.
        RunStatement,
        /// Runs all statements.
        RunAll,
        /// Stops the running statement.
        StopStatement,
        /// Explains how the server runs the statement.
        ExplainStatement,
        /// Formats the statements.
        FormatSql,
        /// Commits the open transaction.
        Commit,
        /// Rolls the open transaction back.
        RollBack,
        /// Moves the selection to the next row of the tree.
        SelectNext,
        /// Moves the selection to the previous row of the tree.
        SelectPrevious,
        /// Opens the selected row of the tree.
        Confirm,
        /// Shows the content of the selected row of the tree.
        Expand,
        /// Hides the content of the selected row of the tree.
        Collapse,
    ]
);

/// Shows a tab by its position, starting at 0.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Action)]
#[action(namespace = yorozu, no_json)]
pub struct ShowTab(pub usize);

/// Registers the commands that work without a window, the keys, and the menus.
pub fn init(cx: &mut App) {
    repeats::init(cx);
    // A dialog has the focus outside the window content, so this handler gets its
    // keys. AppKit asks `QuitQuestion` before the app quits.
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));

    let window = Some(WINDOW_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-,", ShowSettings, window),
        KeyBinding::new("cmd-n", AddConnection, window),
        KeyBinding::new("cmd-o", OpenFile, window),
        KeyBinding::new("cmd-t", NewEditor, window),
        KeyBinding::new("shift-cmd-d", NewComparison, window),
        KeyBinding::new("cmd-w", CloseTab, window),
        KeyBinding::new("shift-cmd-w", CloseWindow, window),
        KeyBinding::new("cmd-m", Minimize, window),
        KeyBinding::new("ctrl-tab", NextTab, window),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, window),
        KeyBinding::new("cmd-f", Find, window),
        KeyBinding::new("alt-cmd-f", FilterSidebar, window),
        KeyBinding::new("alt-cmd-s", ToggleSidebar, window),
        KeyBinding::new("alt-cmd-i", ToggleInspector, window),
        KeyBinding::new("cmd-=", LargerText, window),
        // The key that types a plus sign needs Shift on most keyboards.
        KeyBinding::new("cmd-+", LargerText, window),
        KeyBinding::new("cmd--", SmallerText, window),
        KeyBinding::new("cmd-0", ResetTextSize, window),
        KeyBinding::new("cmd-r", Refresh, window),
        KeyBinding::new("cmd-k", ShowCommands, window),
        KeyBinding::new("cmd-y", ShowHistory, window),
        KeyBinding::new("shift-cmd-e", Export, window),
        KeyBinding::new("cmd-s", ReviewChanges, window),
    ]);
    cx.bind_keys(
        TAB_KEYS
            .iter()
            .enumerate()
            .map(|(index, key)| KeyBinding::new(key, ShowTab(index), window)),
    );

    let tree = Some(TREE_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, tree),
        KeyBinding::new("up", SelectPrevious, tree),
        KeyBinding::new("enter", Confirm, tree),
        KeyBinding::new("right", Expand, tree),
        KeyBinding::new("left", Collapse, tree),
    ]);

    let rows = Some(ROWS_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-z", UndoChange, rows),
        KeyBinding::new("shift-cmd-z", RedoChange, rows),
        KeyBinding::new("shift-cmd-n", InsertRow, rows),
        KeyBinding::new("cmd-d", DuplicateRows, rows),
        KeyBinding::new("cmd-backspace", DeleteRows, rows),
        KeyBinding::new("alt-cmd-backspace", SetNull, rows),
        KeyBinding::new("enter", EditCell, rows),
        KeyBinding::new("cmd-down", FollowReference, rows),
        KeyBinding::new("cmd-up", GoBack, rows),
    ]);

    // The keys of the field win over the keys of the rows around it.
    let cell = Some("YorozuCell > Input");
    cx.bind_keys([
        KeyBinding::new("tab", EditNextCell, cell),
        KeyBinding::new("shift-tab", EditPreviousCell, cell),
        KeyBinding::new("enter", AcceptCell, cell),
        KeyBinding::new("cmd-enter", AcceptCell, cell),
        KeyBinding::new("escape", CancelCell, cell),
        KeyBinding::new("cmd-z", input::Undo, cell),
        KeyBinding::new("shift-cmd-z", input::Redo, cell),
        KeyBinding::new("cmd-backspace", input::DeleteToBeginningOfLine, cell),
    ]);

    // Enter adds a line, so another key accepts the value. The other keys are
    // the same as in a cell.
    for lines in [LINES_CONTEXT, "YorozuLines > Input"] {
        let lines = Some(lines);
        cx.bind_keys([
            KeyBinding::new("tab", EditNextCell, lines),
            KeyBinding::new("shift-tab", EditPreviousCell, lines),
            KeyBinding::new("cmd-enter", AcceptCell, lines),
            KeyBinding::new("escape", CancelCell, lines),
        ]);
    }

    let sql = Some(SQL_CONTEXT);
    let editor = Some("YorozuSql > Input");
    cx.bind_keys([
        KeyBinding::new("cmd-enter", RunStatement, sql),
        KeyBinding::new("shift-cmd-enter", RunAll, sql),
        KeyBinding::new("cmd-.", StopStatement, sql),
        KeyBinding::new("alt-cmd-e", ExplainStatement, sql),
        KeyBinding::new("shift-cmd-f", FormatSql, sql),
        KeyBinding::new("cmd-enter", RunStatement, editor),
        KeyBinding::new("shift-cmd-enter", RunAll, editor),
        // The library uses the keys of the next two commands in a field.
        KeyBinding::new("cmd-.", StopStatement, editor),
        KeyBinding::new("shift-cmd-f", FormatSql, editor),
        KeyBinding::new("cmd-/", input::ToggleComments, editor),
        KeyBinding::new("ctrl-space", input::ShowCompletions, editor),
    ]);
    cx.set_menus(menus());
}

/// Returns a click handler that runs `action`. Buttons, menus, and keys
/// therefore share one implementation.
pub fn dispatch(
    action: impl Action + Clone,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx)
}

fn menus() -> Vec<Menu> {
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu::new(name).items(items);
    vec![
        menu(
            "Yorozu",
            vec![
                MenuItem::action("About Yorozu", About),
                MenuItem::separator(),
                MenuItem::action("Settings…", ShowSettings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide Yorozu", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::action("Show All", ShowAll),
                MenuItem::separator(),
                MenuItem::action("Quit Yorozu", Quit),
            ],
        ),
        menu(
            "File",
            vec![
                MenuItem::action("New Editor", NewEditor),
                MenuItem::action("New Comparison", NewComparison),
                MenuItem::separator(),
                MenuItem::action("Add Connection…", AddConnection),
                MenuItem::action("Open SQLite File…", OpenFile),
                MenuItem::separator(),
                MenuItem::action("Import…", Import),
                MenuItem::action("Export…", Export),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::action("Close Window", CloseWindow),
            ],
        ),
        menu(
            "Edit",
            vec![
                MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
                MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
                MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find", Find),
                MenuItem::action("Filter Connections", FilterSidebar),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Previous Tab", PreviousTab),
                MenuItem::separator(),
                MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
                MenuItem::action("Show or Hide Row Details", ToggleInspector),
                MenuItem::separator(),
                MenuItem::action("Larger Text", LargerText),
                MenuItem::action("Smaller Text", SmallerText),
                MenuItem::action("Original Text Size", ResetTextSize),
                MenuItem::separator(),
                MenuItem::action("Refresh", Refresh),
                MenuItem::action("SQL History…", ShowHistory),
                MenuItem::action("All Commands…", ShowCommands),
            ],
        ),
        menu(
            "Rows",
            vec![
                MenuItem::action("Edit Value", EditCell),
                MenuItem::action("Set to NULL", SetNull),
                MenuItem::separator(),
                MenuItem::action("Add Row", InsertRow),
                MenuItem::action("Duplicate Rows", DuplicateRows),
                MenuItem::action("Delete Rows", DeleteRows),
                MenuItem::separator(),
                MenuItem::action("Undo Change", UndoChange),
                MenuItem::action("Redo Change", RedoChange),
                MenuItem::action("Review Changes…", ReviewChanges),
                MenuItem::action("Discard Changes", DiscardChanges),
                MenuItem::separator(),
                MenuItem::action("Follow Reference", FollowReference),
                MenuItem::action("Go Back", GoBack),
            ],
        ),
        menu(
            "SQL",
            vec![
                MenuItem::action("Run Statement", RunStatement),
                MenuItem::action("Run All", RunAll),
                MenuItem::action("Stop", StopStatement),
                MenuItem::separator(),
                MenuItem::action("Explain", ExplainStatement),
                MenuItem::action("Format", FormatSql),
                MenuItem::separator(),
                MenuItem::action("Commit", Commit),
                MenuItem::action("Roll Back", RollBack),
            ],
        ),
        menu(
            "Window",
            vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
            ],
        ),
        menu(
            "Help",
            vec![MenuItem::action("Yorozu on GitHub", OpenWebsite)],
        ),
    ]
}
