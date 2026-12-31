//! Lists the indexes, the aliases, and the data streams.

use std::collections::{HashMap, HashSet};

use super::{Place, PlaceEntry, PlaceKind, SearchStore, json, request::Read};
use crate::{Access, Control, Data, Error};

/// The start of the names that belong to the product or to a data stream.
const SYSTEM_START: char = '.';

impl SearchStore {
    /// Lists everything with documents.
    pub fn names(&self, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.api.run(control, Access::Read, async |work| {
            let names = work.read(&Read::names()).await?;
            let sizes = match work.read(&Read::sizes(None)).await {
                Ok(sizes) => sizes,
                // The user does not have the privilege. The names are enough.
                Err(Error::Server(error)) => {
                    log::debug!("The number of the documents is unknown: {error}");
                    Data::Null
                }
                Err(error) => return Err(error),
            };
            let nested = match work.read(&Read::nested_fields()).await {
                Ok(nested) => Some(nested),
                Err(error @ (Error::Canceled | Error::Closed)) => return Err(error),
                Err(error) => {
                    log::debug!("The indexes with nested documents are unknown: {error}");
                    None
                }
            };
            Ok(entries(&names, &sizes, nested.as_ref()))
        })
    }
}

/// Returns the number of documents of each index. A closed index has none.
///
/// The server also counts the hidden documents of the nested fields, so an index with such a
/// field has no number. The same applies to all indexes if their fields are unknown.
fn counts<'a>(sizes: &'a Data, nested: Option<&Data>) -> HashMap<&'a str, u64> {
    let (Data::Array(rows), Some(nested)) = (sizes, nested) else {
        return HashMap::new();
    };
    let mut excluded: HashSet<&str> = HashSet::new();
    let fields = json::fields_at(nested, &["fields"]).iter();
    for field in fields.filter_map(|(_, kinds)| kinds.get("nested")) {
        // The server leaves out the list if all indexes have the field.
        let Some(Data::Array(names)) = field.get("indices") else {
            return HashMap::new();
        };
        excluded.extend(names.iter().filter_map(Data::as_text));
    }
    let counts = rows.iter().filter_map(|row| {
        let count = json::text_at(row, &["docs.count"])?.parse().ok()?;
        let name = json::text_at(row, &["index"])?;
        (!excluded.contains(name)).then_some((name, count))
    });
    counts.collect()
}

fn entries(names: &Data, sizes: &Data, nested: Option<&Data>) -> Vec<PlaceEntry> {
    let counts = counts(sizes, nested);
    let list = |kind| {
        let entries = json::list_at(names, &[kind]).iter();
        entries.filter_map(|entry| Some((json::text_at(entry, &["name"])?, entry)))
    };
    let parts_of_streams: HashSet<&str> = list("data_streams")
        .flat_map(|(_, stream)| json::list_at(stream, &["backing_indices"]))
        .filter_map(Data::as_text)
        .collect();
    let indexes = list("indices").map(|(name, index)| {
        let attributes = json::list_at(index, &["attributes"]);
        let is_hidden = attributes
            .iter()
            .any(|text| text.as_text() == Some("hidden"));
        PlaceEntry {
            is_system: name.starts_with(SYSTEM_START)
                || is_hidden
                || parts_of_streams.contains(name),
            count: counts.get(name).copied(),
            place: Place::new(PlaceKind::Index, [name]),
        }
    });
    // An alias can have a condition, so the sum of its indexes could be too large.
    let aliases = list("aliases").map(|(name, _)| PlaceEntry {
        is_system: name.starts_with(SYSTEM_START),
        count: None,
        place: Place::new(PlaceKind::Alias, [name]),
    });
    let streams = list("data_streams").map(|(name, stream)| {
        let parts = json::list_at(stream, &["backing_indices"]).iter();
        let parts = parts.map(|part| counts.get(part.as_text()?).copied());
        PlaceEntry {
            is_system: name.starts_with(SYSTEM_START),
            count: parts.sum(),
            place: Place::new(PlaceKind::DataStream, [name]),
        }
    });
    let mut entries: Vec<PlaceEntry> = indexes.chain(aliases).chain(streams).collect();
    entries.sort_by(|a, b| a.place.name().cmp(b.place.name()));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_names_are_in_one_list() {
        let names = r#"{"indices": [
            {"name": "orders", "aliases": ["shop"], "attributes": ["open"]},
            {"name": "old", "attributes": ["closed"]},
            {"name": "secret", "attributes": ["hidden", "open"]},
            {"name": ".kibana_1", "attributes": ["open"]},
            {"name": ".ds-logs-000001", "attributes": ["open"], "data_stream": "logs"}],
            "aliases": [{"name": "shop", "indices": ["orders"]}],
            "data_streams": [{"name": "logs", "backing_indices": [".ds-logs-000001"],
                "timestamp_field": "@timestamp"}]}"#;
        let sizes = r#"[{"index": "orders", "docs.count": "12"},
            {"index": "old", "docs.count": null}, {"index": ".ds-logs-000001", "docs.count": "5"}]"#;
        let names = Data::parse(names).unwrap();
        let entries = |sizes: &Data, nested: Option<&Data>| {
            let entries = entries(&names, sizes, nested).into_iter();
            let entries = entries.map(|entry| {
                let name = entry.place.name().to_owned();
                (name, entry.place.kind, entry.count, entry.is_system)
            });
            entries.collect::<Vec<_>>()
        };
        let row = |name: &str, kind, count, is_system| (name.to_owned(), kind, count, is_system);
        let sizes = Data::parse(sizes).unwrap();
        let nothing = Data::parse("{}").unwrap();
        assert_eq!(
            entries(&sizes, Some(&nothing)),
            [
                row(".ds-logs-000001", PlaceKind::Index, Some(5), true),
                row(".kibana_1", PlaceKind::Index, None, true),
                row("logs", PlaceKind::DataStream, Some(5), false),
                row("old", PlaceKind::Index, None, false),
                row("orders", PlaceKind::Index, Some(12), false),
                row("secret", PlaceKind::Index, None, true),
                row("shop", PlaceKind::Alias, None, false),
            ]
        );
        let counts = |sizes: &Data, nested: Option<&str>| {
            let nested = nested.map(|text| Data::parse(text).unwrap());
            let entries = entries(sizes, nested.as_ref()).into_iter();
            let known = entries.filter_map(|(name, _, count, _)| count.map(|_| name));
            known.collect::<Vec<String>>()
        };
        let all = [".ds-logs-000001", "logs", "orders"];
        assert_eq!(counts(&sizes, Some("{}")), all);
        // The counts contain the hidden documents of a nested field.
        let nested =
            r#"{"fields": {"items": {"nested": {"type": "nested", "indices": ["orders", "x"]}}}}"#;
        assert_eq!(counts(&sizes, Some(nested)), all[..2]);
        let nested = r#"{"fields": {"a": {"nested": {"indices": [".ds-logs-000001"]}},
            "b": {"nested": {"indices": ["old"]}}}}"#;
        assert_eq!(counts(&sizes, Some(nested)), all[2..]);
        // Without a list, all indexes have the field.
        let nested = r#"{"fields": {"items": {"nested": {"type": "nested"}}}}"#;
        assert_eq!(counts(&sizes, Some(nested)), all[..0]);
        assert_eq!(counts(&sizes, None), all[..0]);
        assert_eq!(counts(&Data::Null, Some("{}")), all[..0]);
    }
}
