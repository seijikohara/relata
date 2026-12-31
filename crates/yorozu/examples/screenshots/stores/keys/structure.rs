//! Describes a database from all its keys.

use std::collections::{BTreeMap, BTreeSet};

use yorozu_core::{KeyEntry, Structure};

use super::{super::listing, Keyspace};

/// The prefix of a name without a colon.
const NO_PREFIX: &str = "(none)";

#[derive(Default)]
struct Group<'a> {
    keys: usize,
    kinds: BTreeSet<&'a str>,
    memory: u64,
}

pub fn describe(keys: &Keyspace) -> Structure {
    let entries: Vec<KeyEntry> = keys.iter().map(|(name, key)| key.entry(name)).collect();
    let expiring = entries.iter().filter(|entry| entry.expires_in.is_some());
    let memory: u64 = entries.iter().filter_map(|entry| entry.memory).sum();
    let statistics = [
        ("Keys", entries.len().to_string()),
        ("Keys with an expiry", expiring.count().to_string()),
        ("Memory of the server", bytes(memory)),
        ("Memory limit", "None".to_owned()),
        ("Eviction policy", "noeviction".to_owned()),
    ];
    let statistics = statistics.map(|(name, value)| [name.to_owned(), value]);
    let note = || Some("The table contains all keys.".to_owned());
    let prefixes = group(&entries, |entry| {
        let name = entry.name.to_string();
        let end = name.find(':');
        end.map_or(NO_PREFIX.to_owned(), |end| name[..=end].to_owned())
    });
    let prefixes = prefixes.into_iter().map(|(prefix, group)| {
        let kinds: Vec<&str> = group.kinds.into_iter().collect();
        [
            prefix,
            group.keys.to_string(),
            kinds.join(", "),
            bytes(group.memory),
        ]
    });
    let types = group(&entries, |entry| entry.kind.name().to_owned());
    let types = types
        .into_iter()
        .map(|(kind, group)| [kind, group.keys.to_string(), bytes(group.memory)]);
    Structure {
        listings: vec![
            listing("Statistics", ["Name", "Value"], statistics, None),
            listing(
                "Name prefixes",
                ["Prefix", "Keys", "Types", "Memory"],
                prefixes,
                note(),
            ),
            listing("Types", ["Type", "Keys", "Memory"], types, note()),
        ],
        definition: None,
    }
}

/// Groups keys by a text. The largest group comes first.
fn group(entries: &[KeyEntry], text: impl Fn(&KeyEntry) -> String) -> Vec<(String, Group<'_>)> {
    let mut groups: BTreeMap<String, Group<'_>> = BTreeMap::new();
    for entry in entries {
        let group = groups.entry(text(entry)).or_default();
        group.keys += 1;
        group.kinds.insert(entry.kind.name());
        group.memory += entry.memory.unwrap_or_default();
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, group)| std::cmp::Reverse(group.keys));
    groups
}

/// Writes a size. The keys of the sample need less than a megabyte.
fn bytes(size: u64) -> String {
    const STEP: u64 = 1024;
    if size < STEP {
        return format!("{size} bytes");
    }
    let tenths = size * 10 / STEP;
    format!("{}.{} KB", tenths / 10, tenths % 10)
}
