//! Describes a database: its statistics, and the keys of a sample.

use std::{collections::BTreeMap, time::Duration};

use super::{
    Structure,
    info::Info,
    scan::{describe, sample},
    wire::{Wire, command},
};
use crate::{Error, KeyEntry, Listing};

/// The largest number of keys in the sample.
const SAMPLE_SIZE: usize = 2_000;
/// The largest number of rows for the name prefixes. The most frequent ones come first.
const MAX_PREFIXES: usize = 100;
/// Separates the prefix of a name from the rest.
const SEPARATOR: u8 = b':';
/// The prefix of a name without a separator.
const NO_PREFIX: &str = "(none)";
const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];

/// Describes a database.
pub(super) async fn describe_database(wire: &Wire, database: u32) -> Result<Structure, Error> {
    let commands = [
        command(["INFO", "keyspace"]),
        command(["INFO", "memory"]),
        command(["DBSIZE"]),
    ];
    let answers = wire.requests(&commands).await?;
    let size = answers.get(2).and_then(super::integer);
    let statistics = statistics(&Info::read(&answers), database, size);
    let names = sample(wire, SAMPLE_SIZE).await?;
    let entries = describe(wire, names).await?;
    let is_complete = size.is_some_and(|size| usize::try_from(size) == Ok(entries.len()));
    let note = if is_complete {
        "The table contains all keys.".to_owned()
    } else {
        format!("The table comes from a sample of {} keys.", entries.len())
    };
    let columns = ["Keys", "Types", "Memory"];
    let mut listings = vec![statistics];
    for (title, name, groups) in [
        ("Name prefixes", "Prefix", group(&entries, prefix)),
        (
            "Types",
            "Type",
            group(&entries, |entry| entry.kind.name().to_owned()),
        ),
    ] {
        let mut rows = groups;
        rows.truncate(MAX_PREFIXES);
        // The column with the types repeats the first one in the list of the types.
        let has_types = title != "Types";
        let columns = columns
            .into_iter()
            .filter(|name| has_types || *name != "Types");
        listings.push(Listing {
            title: title.to_owned(),
            columns: [name]
                .into_iter()
                .chain(columns)
                .map(str::to_owned)
                .collect(),
            rows: rows
                .into_iter()
                .map(|(name, group)| group.row(name, has_types))
                .collect(),
            note: Some(note.clone()),
        });
    }
    Ok(Structure {
        listings,
        definition: None,
    })
}

/// Lists the numbers that the server supplies.
fn statistics(info: &Info, database: u32, size: Option<i64>) -> Listing {
    let count = info
        .databases()
        .into_iter()
        .find_map(|(number, count)| (number == database).then_some(count));
    let mut rows = Vec::new();
    let mut add = |name: &str, value: Option<String>| {
        if let Some(value) = value {
            rows.push(vec![name.to_owned(), value]);
        }
    };
    let keys = count.map(|count| count.keys.to_string());
    add("Keys", size.map(|size| size.to_string()).or(keys));
    add(
        "Keys with an expiry",
        count.map(|count| count.expiring.to_string()),
    );
    let time = count.map(|count| count.average_time);
    add(
        "Average time to live",
        time.filter(|time| *time > 0)
            .map(|time| duration(Duration::from_millis(time))),
    );
    let memory = info.get("used_memory").and_then(|size| size.parse().ok());
    add("Memory of the server", memory.map(bytes));
    let limit = info.get("maxmemory").and_then(|size| size.parse().ok());
    add(
        "Memory limit",
        limit.map(|limit| match limit {
            0 => "None".to_owned(),
            limit => bytes(limit),
        }),
    );
    add(
        "Eviction policy",
        info.get("maxmemory_policy").map(str::to_owned),
    );
    Listing {
        title: "Statistics".to_owned(),
        columns: vec!["Name".to_owned(), "Value".to_owned()],
        rows,
        note: None,
    }
}

/// The keys of a sample that have the same property.
#[derive(Debug, Default)]
struct Group<'a> {
    keys: usize,
    kinds: BTreeMap<&'a str, usize>,
    memory: Option<u64>,
}

impl Group<'_> {
    fn row(self, name: String, has_types: bool) -> Vec<String> {
        let mut row = vec![name, self.keys.to_string()];
        if has_types {
            let kinds: Vec<&str> = self.kinds.into_keys().collect();
            row.push(kinds.join(", "));
        }
        row.push(self.memory.map_or_else(String::new, bytes));
        row
    }
}

/// Groups keys by a text. The largest group comes first.
fn group(entries: &[KeyEntry], text: impl Fn(&KeyEntry) -> String) -> Vec<(String, Group<'_>)> {
    let mut groups: BTreeMap<String, Group<'_>> = BTreeMap::new();
    for entry in entries {
        let group = groups.entry(text(entry)).or_default();
        group.keys += 1;
        *group.kinds.entry(entry.kind.name()).or_default() += 1;
        if let Some(memory) = entry.memory {
            *group.memory.get_or_insert_default() += memory;
        }
    }
    let mut groups: Vec<(String, Group<'_>)> = groups.into_iter().collect();
    groups.sort_by_key(|(_, group)| std::cmp::Reverse(group.keys));
    groups
}

/// Returns the part of a name before the first separator, with the separator.
fn prefix(entry: &KeyEntry) -> String {
    let name = &entry.name.0;
    match name.iter().position(|byte| *byte == SEPARATOR) {
        Some(end) => super::KeyName(name[..=end].to_vec()).to_string(),
        None => NO_PREFIX.to_owned(),
    }
}

/// Writes a size with one decimal place.
fn bytes(size: u64) -> String {
    const STEP: u64 = 1024;
    let mut unit = 0;
    let mut divisor = 1;
    while size / divisor >= STEP && unit + 1 < UNITS.len() {
        unit += 1;
        divisor *= STEP;
    }
    if unit == 0 {
        return format!("{size} {}", UNITS[0]);
    }
    let tenths = size / (divisor / STEP) * 10 / STEP;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// Writes a time with its two largest units.
fn duration(time: Duration) -> String {
    let seconds = time.as_secs();
    let units = [
        (seconds / 86_400, "d"),
        (seconds / 3_600 % 24, "h"),
        (seconds / 60 % 60, "min"),
        (seconds % 60, "s"),
    ];
    let first = units.iter().position(|(count, _)| *count > 0);
    let Some(first) = first else {
        return format!("{} ms", time.as_millis());
    };
    let parts = units.iter().skip(first).take(2);
    let parts: Vec<String> = parts
        .filter(|(count, _)| *count > 0)
        .map(|(count, unit)| format!("{count} {unit}"))
        .collect();
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use redis::Value;

    use super::*;
    use crate::{KeyKind, KeyName};

    fn entry(name: &str, kind: KeyKind, memory: Option<u64>) -> KeyEntry {
        KeyEntry {
            name: KeyName::new(name),
            kind,
            expires_in: None,
            length: None,
            memory,
        }
    }

    #[test]
    fn keys_with_the_same_prefix_are_a_group() {
        let entries = [
            entry("counter", KeyKind::Text, None),
            entry("user:1", KeyKind::Hash, Some(1000)),
            entry("user:2:name", KeyKind::Text, Some(1000)),
        ];
        let rows: Vec<Vec<String>> = group(&entries, prefix)
            .into_iter()
            .map(|(name, group)| group.row(name, true))
            .collect();
        assert_eq!(
            rows,
            [
                ["user:", "2", "Hash, Text", "1.9 KB"],
                ["(none)", "1", "Text", ""],
            ]
        );
    }

    #[test]
    fn the_statistics_belong_to_the_database() {
        let text = "db0:keys=9,expires=1\r\ndb3:keys=5,expires=2,avg_ttl=90061000\r\n\
                    used_memory:1572864\r\nmaxmemory:0\r\nmaxmemory_policy:noeviction\r\n";
        let info = Info::read([&Value::BulkString(text.into())]);
        assert_eq!(
            statistics(&info, 3, Some(6)).rows,
            [
                ["Keys", "6"],
                ["Keys with an expiry", "2"],
                ["Average time to live", "1 d 1 h"],
                ["Memory of the server", "1.5 MB"],
                ["Memory limit", "None"],
                ["Eviction policy", "noeviction"],
            ]
        );
        assert!(statistics(&Info::default(), 0, None).rows.is_empty());
    }

    #[test]
    fn sizes_and_times_are_short() {
        assert_eq!(bytes(1023), "1023 bytes");
        assert_eq!(bytes(1024), "1.0 KB");
        assert_eq!(bytes(u64::MAX), "16777215.9 TB");
        assert_eq!(duration(Duration::from_millis(5)), "5 ms");
        assert_eq!(duration(Duration::from_secs(60)), "1 min");
        assert_eq!(duration(Duration::from_secs(3_725)), "1 h 2 min");
    }
}
