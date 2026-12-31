//! Reads the nodes of a label and the relationships of a type.

use std::time::Instant;

use super::{
    ChangePlan, ChangeReport, DocumentChange, DocumentPage, DocumentQuery, Documents, Mark,
    Neo4jStore, Permit, Place, PlaceKind,
    changes::{document, write_changes},
    message::Statement,
    places,
    script::check,
    words::quote,
};
use crate::{Access, Control, Direction, Error, SyntaxProblem};

/// Returns the start of a statement for a place, and the variable for its content.
fn select(place: &Place, filter: &str) -> Result<(String, &'static str), Error> {
    check(filter).map_err(Error::Syntax)?;
    let name = quote(place.name());
    let (pattern, variable) = match place.kind {
        PlaceKind::Label => (format!("(n:{name})"), "n"),
        PlaceKind::RelationshipType => (format!("(a)-[r:{name}]->(b)"), "r"),
        _ => {
            return Err(Error::NotPossible(
                "Only labels and types of relationships have a content.".to_owned(),
            ));
        }
    };
    Ok((format!("MATCH {pattern}"), variable))
}

/// Adds the condition of the user, and calculates its position in the text.
fn with_filter(start: &str, filter: &str, end: &str) -> Statement {
    if super::words::split(filter).tokens.is_empty() {
        // The text can still contain a comment.
        return Statement {
            origin: 0..0,
            ..Statement::read(format!("{start}{end}"))
        };
    }
    // The last line can be a comment, so the parenthesis needs a line of its own.
    let start = format!("{start} WHERE (");
    Statement {
        origin: start.len()..start.len() + filter.len(),
        ..Statement::read(format!("{start}{filter}\n){end}"))
    }
}

/// Writes the statement for a page. It reads one more row to find out if more follow.
fn page(place: &Place, query: &DocumentQuery, skipped: usize) -> Result<Statement, Error> {
    let (start, variable) = select(place, &query.filter)?;
    let mut end = format!(" RETURN {variable} ORDER BY ");
    for (name, direction) in &query.sort {
        let direction = match direction {
            Direction::Ascending => "ASC",
            Direction::Descending => "DESC",
        };
        end.push_str(&format!("{variable}.{} {direction}, ", quote(name)));
    }
    // The identifier gives equal values a fixed order.
    end.push_str(&format!("elementId({variable}) SKIP $skip LIMIT $limit"));
    Ok(with_filter(&start, &query.filter, &end)
        .with_number("skip", skipped)
        .with_number("limit", query.page_size.saturating_add(1)))
}

fn count(place: &Place, filter: &str) -> Result<Statement, Error> {
    let (start, variable) = select(place, filter)?;
    let end = format!(" RETURN count({variable}) AS count");
    let statement = with_filter(&start, filter, &end);
    if statement.origin.is_empty() {
        // The database keeps the number for a pattern without names for the nodes.
        return Ok(Statement::read(places::count(place.kind, place.name())));
    }
    Ok(statement)
}

impl Documents for Neo4jStore {
    fn example(&self, place: &Place) -> String {
        match place.kind {
            PlaceKind::RelationshipType => "r.total > 100",
            _ => "n.total > 100",
        }
        .to_owned()
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        check(filter)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let skipped = match after {
            None => 0,
            Some(Mark(text)) => text.parse().map_err(|_| {
                Error::NotPossible("The mark is not from this connection.".to_owned())
            })?,
        };
        let statement = page(place, query, skipped)?;
        let database = self.database(Some(place));
        let start = Instant::now();
        let rows = self.api.run(control, Access::Read, async |work| {
            work.rows(database, &statement).await
        })?;
        let elapsed = start.elapsed();
        let next =
            (rows.len() > query.page_size).then(|| Mark((skipped + query.page_size).to_string()));
        let documents: Vec<_> = rows
            .into_iter()
            .take(query.page_size)
            .filter_map(|row| row.into_iter().next())
            .map(document)
            .collect();
        let names = documents.iter().flat_map(|item| item.fields());
        self.names
            .add_properties(database, names.map(|(name, _)| name.as_str()));
        Ok(DocumentPage {
            documents,
            next,
            elapsed,
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let statement = count(place, filter)?;
        let database = self.database(Some(place));
        let rows = self.api.run(control, Access::Read, async |work| {
            work.rows(database, &statement).await
        })?;
        let count = rows.first().and_then(|row| row.first()?.as_integer());
        Ok(count.and_then(|count| count.try_into().ok()).unwrap_or(0))
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        Ok(ChangePlan {
            commands: write_changes(place, changes)?,
            notes: Vec::new(),
            is_atomic: true,
        })
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        _: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        self.perform(place, changes, control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_a_fixed_order() {
        let query = DocumentQuery {
            filter: "n.total > 1 // large".to_owned(),
            sort: vec![("a`b".to_owned(), Direction::Descending)],
            page_size: 100,
        };
        let place = Place::new(PlaceKind::Label, ["neo4j", "Shop"]);
        let statement = page(&place, &query, 200).unwrap();
        assert_eq!(
            statement.text,
            "MATCH (n:`Shop`) WHERE (n.total > 1 // large\n) RETURN n \
             ORDER BY n.`a``b` DESC, elementId(n) SKIP $skip LIMIT $limit"
        );
        assert_eq!(&statement.text[statement.origin.clone()], query.filter);
        assert_eq!(statement.parameters["skip"]["_value"], "200");
        assert_eq!(statement.parameters["limit"]["_value"], "101");
        assert_eq!(statement.access, Access::Read);
    }

    #[test]
    fn a_count_without_a_condition_uses_the_records() {
        let place = Place::new(PlaceKind::RelationshipType, ["neo4j", "BOUGHT"]);
        assert_eq!(
            count(&place, " // all").unwrap().text,
            "MATCH ()-[r:`BOUGHT`]->() RETURN count(r) AS count"
        );
        assert_eq!(
            count(&place, "a.x = b.x").unwrap().text,
            "MATCH (a)-[r:`BOUGHT`]->(b) WHERE (a.x = b.x\n) RETURN count(r) AS count"
        );
        assert!(matches!(
            count(&place, "true) RETURN 1"),
            Err(Error::Syntax(_))
        ));
        let database = Place::new(PlaceKind::Database, ["neo4j"]);
        assert!(count(&database, "").is_err());
    }
}
