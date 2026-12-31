//! Describes an index, an alias, and a data stream.

use super::{Place, PlaceKind, SearchStore, Structure, json, mapping, request, request::Read};
use crate::{Access, Control, Data, Error, Fields, Listing};

const SHARDS: &str = "index.number_of_shards";
const REPLICAS: &str = "index.number_of_replicas";
const REFRESH: &str = "index.refresh_interval";
/// The value that the server uses without a setting.
const DEFAULT_REFRESH: &str = "1s";
/// The settings that the server chooses. A new index cannot have them.
const SERVER_SETTINGS: [&str; 5] = [
    "index.creation_date",
    "index.creation_date_string",
    "index.provided_name",
    "index.uuid",
    "index.verified_before_close",
];
/// The start of the names of more settings that the server chooses.
const SERVER_SETTING_GROUPS: [&str; 4] = [
    "index.resize.",
    "index.routing.allocation.initial_recovery.",
    "index.shrink.",
    "index.version.",
];

impl SearchStore {
    /// Describes a place.
    pub fn describe(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        let name = place.name();
        self.api.run(control, Access::Read, async |work| {
            let indexes = work.read(&Read::index(name)).await?;
            self.known.learn_mappings(place, &indexes);
            let sizes = match work.read(&Read::sizes(Some(name))).await {
                Ok(sizes) => sizes,
                // The user does not have the privilege.
                Err(Error::Server(error)) => {
                    log::debug!("The state of the indexes is unknown: {error}");
                    Data::Null
                }
                Err(error) => return Err(error),
            };
            Ok(structure(place, &indexes, &sizes))
        })
    }
}

fn structure(place: &Place, indexes: &Data, sizes: &Data) -> Structure {
    let indexes = json::fields_at(indexes, &[]);
    let mut listings = vec![fields(indexes)];
    if place.kind != PlaceKind::Index {
        listings.push(members(indexes, sizes));
    }
    listings.push(aliases(place, indexes));
    listings.push(settings(indexes, sizes));
    Structure {
        listings,
        definition: definition(place, indexes),
    }
}

fn listing<const N: usize>(title: &str, columns: [&str; N], rows: Vec<Vec<String>>) -> Listing {
    Listing {
        title: title.to_owned(),
        columns: columns.map(str::to_owned).into(),
        rows,
        note: None,
    }
}

/// Adds a text to a list if the list does not contain it.
fn add(texts: &mut Vec<String>, text: String) {
    if !text.is_empty() && !texts.contains(&text) {
        texts.push(text);
    }
}

/// Lists the fields of all indexes. An index can have another type for the same name.
fn fields(indexes: &[(String, Data)]) -> Listing {
    let mut rows: Vec<(String, Vec<String>, Vec<String>)> = Vec::new();
    for (_, index) in indexes {
        let mapping = index.get("mappings").unwrap_or(&Data::Null);
        let fields = mapping::fields(mapping);
        for field in fields.iter().filter(|field| !field.is_other_form) {
            let position = rows.iter().position(|(name, ..)| *name == field.name);
            let position = position.unwrap_or_else(|| {
                rows.push((field.name.clone(), Vec::new(), Vec::new()));
                rows.len() - 1
            });
            let (_, kinds, details) = &mut rows[position];
            add(kinds, field.kind.to_owned());
            add(details, detail(field));
        }
    }
    let rows = rows.into_iter();
    let rows = rows.map(|(name, kinds, details)| vec![name, kinds.join(", "), details.join("; ")]);
    listing("Fields", ["Name", "Type", "Details"], rows.collect())
}

/// Describes the parameters and the other forms of a field.
fn detail(field: &mapping::Field<'_>) -> String {
    let parameters = json::fields_at(field.definition, &[]).iter();
    let parameters = parameters
        .filter(|(name, _)| !["type", "properties", "fields"].contains(&name.as_str()))
        .map(|(name, value)| format!("{name}: {}", json::plain(value)));
    let forms = json::fields_at(field.definition, &["fields"]).iter();
    let forms = forms.map(|(name, form)| {
        let kind = json::text_at(form, &["type"]).unwrap_or_default();
        format!("also {}.{name} ({kind})", field.name)
    });
    parameters.chain(forms).collect::<Vec<_>>().join(", ")
}

/// Returns a column of the list with the sizes.
fn size<'a>(sizes: &'a Data, index: &str, column: &str) -> &'a str {
    let Data::Array(rows) = sizes else {
        return "";
    };
    let mut rows = rows.iter();
    let row = rows.find(|row| json::text_at(row, &["index"]) == Some(index));
    row.and_then(|row| json::text_at(row, &[column]))
        .unwrap_or_default()
}

fn members(indexes: &[(String, Data)], sizes: &Data) -> Listing {
    let rows = indexes.iter().map(|(name, _)| {
        let columns = ["status", "docs.count", "store.size"];
        let columns = columns.map(|column| size(sizes, name, column).to_owned());
        [name.clone()].into_iter().chain(columns).collect()
    });
    listing(
        "Indexes",
        ["Name", "State", "Documents", "Size"],
        rows.collect(),
    )
}

/// Lists the other names. For an alias, the list contains only its own rules.
fn aliases(place: &Place, indexes: &[(String, Data)]) -> Listing {
    let rows = indexes.iter().flat_map(|(index, definition)| {
        let aliases = json::fields_at(definition, &["aliases"]).iter();
        let aliases =
            aliases.filter(|(name, _)| place.kind != PlaceKind::Alias || name == place.name());
        aliases.map(|(name, rules)| {
            let details = json::fields_at(rules, &[]).iter();
            let details = details.map(|(name, value)| format!("{name}: {}", json::plain(value)));
            let details = details.collect::<Vec<_>>().join(", ");
            vec![name.clone(), index.clone(), details]
        })
    });
    listing("Aliases", ["Name", "Index", "Details"], rows.collect())
}

fn is_server_setting(name: &str) -> bool {
    SERVER_SETTINGS.contains(&name)
        || SERVER_SETTING_GROUPS
            .iter()
            .any(|start| name.starts_with(start))
}

/// Lists the settings. Several indexes can have different values.
fn settings(indexes: &[(String, Data)], sizes: &Data) -> Listing {
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    let mut put = |name: &str, value: String| {
        let position = rows.iter().position(|(known, _)| known == name);
        let position = position.unwrap_or_else(|| {
            rows.push((name.to_owned(), Vec::new()));
            rows.len() - 1
        });
        add(&mut rows[position].1, value);
    };
    for (index, definition) in indexes {
        let settings = json::fields_at(definition, &["settings"]);
        let value = |name| {
            let value = settings.iter().find(|(known, _)| known == name);
            value.map(|(_, value)| json::plain(value))
        };
        put("Shards", value(SHARDS).unwrap_or_default());
        put("Replicas", value(REPLICAS).unwrap_or_default());
        let refresh = value(REFRESH).unwrap_or_else(|| format!("{DEFAULT_REFRESH} (default)"));
        put("Refresh interval", refresh);
        put("State", size(sizes, index, "status").to_owned());
        put("Health", size(sizes, index, "health").to_owned());
    }
    for (_, definition) in indexes {
        for (name, value) in json::fields_at(definition, &["settings"]) {
            if ![SHARDS, REPLICAS, REFRESH].contains(&name.as_str()) && !is_server_setting(name) {
                put(name, json::plain(value));
            }
        }
    }
    let rows = rows.into_iter().filter(|(_, values)| !values.is_empty());
    let rows = rows.map(|(name, values)| vec![name, values.join(", ")]);
    listing("Settings", ["Name", "Value"], rows.collect())
}

/// Writes the request that creates the place.
fn definition(place: &Place, indexes: &[(String, Data)]) -> Option<String> {
    let name = place.name();
    match place.kind {
        // The server creates the indexes with a template.
        PlaceKind::DataStream => Some(format!("PUT /_data_stream/{}", request::encode(name))),
        PlaceKind::Alias => {
            let actions = indexes.iter().filter_map(|(index, definition)| {
                let rules = json::fields_at(definition, &["aliases", name]).iter();
                json::at(definition, &["aliases", name])?;
                let mut action: Fields = vec![
                    ("index".to_owned(), Data::text(index)),
                    ("alias".to_owned(), Data::text(name)),
                ];
                action.extend(rules.cloned());
                Some(json::object([("add", Data::Object(action))]))
            });
            let body = json::object([("actions", Data::Array(actions.collect()))]);
            Some(format!("POST /_aliases\n{}", body.to_pretty_text()))
        }
        _ => {
            let (_, index) = indexes.first()?;
            let settings = json::fields_at(index, &["settings"]).iter();
            let settings = settings.filter(|(name, _)| !is_server_setting(name));
            let parts = [
                ("settings", settings.cloned().collect()),
                ("mappings", json::fields_at(index, &["mappings"]).to_vec()),
                ("aliases", json::fields_at(index, &["aliases"]).to_vec()),
            ];
            let parts = parts.into_iter().filter(|(_, fields)| !fields.is_empty());
            let parts = parts.map(|(name, fields)| (name.to_owned(), Data::Object(fields)));
            let body = Data::Object(parts.collect());
            let name = request::encode(name);
            Some(format!("PUT /{name}\n{}", body.to_pretty_text()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDERS: &str = r#"{
        "aliases": {"shop": {"filter": {"term": {"status": "open"}}}, "all": {}},
        "mappings": {"properties": {"title": {"type": "text", "analyzer": "english",
            "fields": {"raw": {"type": "keyword"}}}, "at": {"type": "date",
            "format": "yyyy"}, "customer": {"properties": {"id": {"type": "long"}}}}},
        "settings": {"index.creation_date": "1", "index.number_of_replicas": "0",
            "index.number_of_shards": "2", "index.provided_name": "orders", "index.uuid": "u",
            "index.version.created": "1", "index.codec": "best_compression"}}"#;
    const OTHER: &str = r#"{"aliases": {"shop": {}},
        "mappings": {"properties": {"title": {"type": "keyword"}}},
        "settings": {"index.number_of_replicas": "1", "index.number_of_shards": "2",
            "index.refresh_interval": "30s"}}"#;
    const SIZES: &str = r#"[{"index": "orders", "health": "green", "status": "open",
        "docs.count": "3", "store.size": "9kb"}]"#;

    fn describe(kind: PlaceKind, name: &str, indexes: &[(&str, &str)]) -> Structure {
        let indexes = indexes
            .iter()
            .map(|(name, text)| ((*name).to_owned(), Data::parse(text).unwrap()));
        let sizes = Data::parse(SIZES).unwrap();
        structure(
            &Place::new(kind, [name]),
            &Data::Object(indexes.collect()),
            &sizes,
        )
    }

    #[test]
    fn an_index_has_fields_aliases_and_settings() {
        let structure = describe(PlaceKind::Index, "orders", &[("orders", ORDERS)]);
        let [fields, aliases, settings] = structure.listings.as_slice() else {
            panic!("{structure:?}");
        };
        assert_eq!(
            fields.rows,
            [
                [
                    "title",
                    "text",
                    "analyzer: english, also title.raw (keyword)"
                ],
                ["at", "date", "format: yyyy"],
                ["customer", "object", ""],
                ["customer.id", "long", ""],
            ]
        );
        assert_eq!(
            aliases.rows[0][2],
            r#"filter: {"term": {"status": "open"}}"#
        );
        assert_eq!(
            settings.rows,
            [
                ["Shards", "2"],
                ["Replicas", "0"],
                ["Refresh interval", "1s (default)"],
                ["State", "open"],
                ["Health", "green"],
                ["index.codec", "best_compression"],
            ]
        );
        let definition = structure.definition.unwrap();
        let (line, body) = definition.split_once('\n').unwrap();
        assert_eq!(line, "PUT /orders");
        let body = Data::parse(body).unwrap();
        let names: Vec<&str> = json::fields_at(&body, &["settings"])
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "index.number_of_replicas",
                "index.number_of_shards",
                "index.codec"
            ]
        );
        assert!(json::at(&body, &["aliases", "shop", "filter"]).is_some());
    }

    #[test]
    fn an_alias_has_the_rules_of_its_indexes() {
        let indexes = [("orders", ORDERS), ("other", OTHER)];
        let structure = describe(PlaceKind::Alias, "shop", &indexes);
        let [fields, members, aliases, settings] = structure.listings.as_slice() else {
            panic!("{structure:?}");
        };
        assert_eq!(fields.rows[0][1], "text, keyword");
        assert_eq!(members.rows[0], ["orders", "open", "3", "9kb"]);
        assert_eq!(members.rows[1], ["other", "", "", ""]);
        assert_eq!(aliases.rows.len(), 2);
        assert_eq!(settings.rows[1], ["Replicas", "0, 1"]);
        let definition = structure.definition.unwrap();
        let body = definition.strip_prefix("POST /_aliases\n").unwrap();
        let body = Data::parse(body).unwrap();
        let actions = json::list_at(&body, &["actions"]);
        assert_eq!(actions.len(), 2);
        assert!(json::at(&actions[0], &["add", "filter"]).is_some());
        assert_eq!(json::text_at(&actions[1], &["add", "index"]), Some("other"));
    }
}
