//! The page without a connection.

use gpui_kit::{
    IntoElement, ParentElement as _, Rems, Styled as _,
    component::{
        button::{Button, ButtonVariants as _},
        empty::EmptyContent,
        h_flex,
    },
    rems,
};

use super::elements::{empty, empty_description};
use crate::{
    actions::{AddConnection, OpenFile, WINDOW_CONTEXT, dispatch},
    assets::IconName,
};

/// The width of the two buttons.
const COMMANDS_WIDTH: Rems = rems(30.);

pub fn render() -> impl IntoElement {
    let explanation = "Yorozu reads and changes MySQL, MariaDB, PostgreSQL, SQLite, and SQL \
                       Server databases. Yorozu also supports MongoDB, Neo4j, Redis, Valkey, \
                       Elasticsearch, OpenSearch, DynamoDB, and Cassandra. The Keychain of \
                       macOS keeps the passwords.";
    let add = Button::new("add")
        .primary()
        .icon(IconName::Plus)
        .label("Add a connection…")
        .tooltip_with_action(
            "Enter the address of a server",
            &AddConnection,
            Some(WINDOW_CONTEXT),
        )
        .on_click(dispatch(AddConnection));
    let open = Button::new("open")
        .outline()
        .icon(IconName::Database)
        .label("Open a SQLite file…")
        .tooltip_with_action("Select a file on this Mac", &OpenFile, Some(WINDOW_CONTEXT))
        .on_click(dispatch(OpenFile));
    let commands = h_flex()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .child(add)
        .child(open);
    let drop_hint = "Or drop a SQLite file anywhere in this window";
    empty(
        IconName::Database,
        "Add a connection",
        Some(explanation.into()),
    )
    .content(
        EmptyContent::new()
            .max_w(COMMANDS_WIDTH)
            .child(commands)
            .child(empty_description(drop_hint)),
    )
}
