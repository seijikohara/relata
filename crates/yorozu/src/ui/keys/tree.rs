//! The levels of the names. A colon separates the parts of a name.

use std::collections::HashSet;

use yorozu_core::KeyName;

const SEPARATOR: u8 = b':';

/// A row of the list of the keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// The names with the same start.
    Group {
        /// The start of the names with the colon at its end.
        prefix: Vec<u8>,
        /// The number of bytes of the prefix that the groups above show.
        start: usize,
        depth: usize,
        /// The number of keys that the app read.
        count: usize,
        is_open: bool,
    },
    Key {
        /// The position in the list of the names.
        index: usize,
        /// The number of bytes that the groups above show.
        start: usize,
        depth: usize,
    },
}

/// Returns the rows of a tree. `open` contains the prefixes of the open groups.
pub fn rows(names: &[&KeyName], open: &HashSet<Vec<u8>>) -> Vec<Row> {
    let mut sorted: Vec<usize> = (0..names.len()).collect();
    sorted.sort_by_key(|index| names[*index]);
    let mut rows = Vec::new();
    // The lengths of the prefixes of the open groups around the next name.
    let mut groups: Vec<usize> = Vec::new();
    let mut position = 0;
    let mut previous: &[u8] = &[];
    while let Some(index) = sorted.get(position) {
        let name = names[*index].0.as_slice();
        while groups
            .last()
            .is_some_and(|end| !name.starts_with(&previous[..*end]))
        {
            groups.pop();
        }
        previous = name;
        loop {
            let start = groups.last().copied().unwrap_or_default();
            let depth = groups.len();
            let Some(length) = name[start..].iter().position(|byte| *byte == SEPARATOR) else {
                rows.push(Row::Key {
                    index: *index,
                    start,
                    depth,
                });
                position += 1;
                break;
            };
            let end = start + length + 1;
            let prefix = &name[..end];
            let count =
                sorted[position..].partition_point(|index| names[*index].0.starts_with(prefix));
            let is_open = open.contains(prefix);
            rows.push(Row::Group {
                prefix: prefix.to_vec(),
                start,
                depth,
                count,
                is_open,
            });
            if !is_open {
                position += count;
                break;
            }
            groups.push(end);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn describe(names: &[&str], open: &[&str]) -> Vec<String> {
        let names: Vec<KeyName> = names.iter().map(|name| KeyName::new(*name)).collect();
        let names: Vec<&KeyName> = names.iter().collect();
        let open = open.iter().map(|prefix| prefix.as_bytes().to_vec());
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
        let rows = rows(&names, &open.collect()).into_iter();
        rows.map(|row| match row {
            Row::Group {
                prefix,
                start,
                depth,
                count,
                is_open,
            } => {
                let mark = if is_open { "-" } else { "+" };
                format!("{depth}{mark}{} ({count})", text(&prefix[start..]))
            }
            Row::Key {
                index,
                start,
                depth,
            } => format!("{depth} {}", text(&names[index].0[start..])),
        })
        .collect()
    }

    #[test]
    fn a_group_counts_the_keys_below_it() {
        let names = ["user:2:cart", "events", "user:1", "user:2:name", "user"];
        assert_eq!(describe(&names, &[]), ["0 events", "0 user", "0+user: (3)"]);
        assert_eq!(
            describe(&names, &["user:"]),
            ["0 events", "0 user", "0-user: (3)", "1 1", "1+2: (2)"]
        );
        assert_eq!(
            describe(&names, &["user:", "user:2:"])[4..],
            ["1-2: (2)", "2 cart", "2 name"]
        );
        // A closed group hides the open groups below it.
        assert_eq!(describe(&names, &["user:2:"]).len(), 3);
    }

    #[test]
    fn empty_parts_have_groups_too() {
        assert_eq!(
            describe(&[":", "a::b", "a:"], &[":", "a:", "a::"]),
            ["0-: (1)", "1 ", "0-a: (2)", "1 ", "1-: (1)", "2 b"]
        );
        assert_eq!(describe(&[], &[]), Vec::<String>::new());
    }

    #[test]
    fn many_levels_need_no_deep_recursion_while_they_are_closed() {
        let name = ":".repeat(100_000);
        assert_eq!(describe(&[&name], &[]), ["0+: (1)"]);
    }
}
