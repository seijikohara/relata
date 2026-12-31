//! Reads the nodes and the relationships that belong to a node.

use std::sync::Arc;

use yorozu_core::{Access, Control, Data, DataStore, Error, Place, Reply};

/// The largest number of relationships that one step adds. More relationships cover the
/// picture.
pub const RELATIONSHIP_LIMIT: usize = 50;

/// The database that a graph comes from.
#[derive(Clone, Debug)]
pub struct Source {
    pub store: Arc<DataStore>,
    pub place: Option<Place>,
}

/// The relationships of a node with the nodes at their ends.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub values: Vec<Data>,
    /// Whether the node has more relationships than the limit.
    pub has_more: bool,
}

/// Returns the statement for the relationships of a node.
fn statement(id: &str) -> String {
    // One more row tells that the node has more relationships.
    let limit = RELATIONSHIP_LIMIT + 1;
    let id = quote(id);
    format!("MATCH (n)-[r]-(m) WHERE elementId(n) = {id} RETURN n, r, m LIMIT {limit}")
}

/// Writes a text in the syntax of Cypher.
fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// Reads the relationships of a node. The function blocks.
pub(super) fn read(source: &Source, id: &str, control: &Control) -> Result<Found, Error> {
    let console = source.store.console();
    let text = statement(id);
    let mut found = Found::default();
    let commands = console.plan(&text, 0..text.len());
    // The statement has no permission, so the server refuses a change.
    for command in commands
        .iter()
        .filter(|command| command.access == Access::Read)
    {
        console.run(
            command,
            source.place.as_ref(),
            RELATIONSHIP_LIMIT,
            None,
            control,
            &mut |reply| match reply {
                Reply::Rows { rows, .. } => found.values.extend(rows.into_iter().flatten()),
                Reply::Truncated => found.has_more = true,
                Reply::Documents(_) | Reply::Value(_) | Reply::Message(_) => {}
            },
        )?;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identifier_cannot_end_the_text() {
        assert_eq!(quote("4:a-b:12"), "\"4:a-b:12\"");
        assert_eq!(quote("\" OR 1=1 //"), "\"\\\" OR 1=1 //\"");
        assert_eq!(quote("a\\"), "\"a\\\\\"");
        assert_eq!(quote("a\nb"), "\"a\\nb\"");
        assert!(statement("7").contains("elementId(n) = \"7\" RETURN n, r, m LIMIT 51"));
    }
}
