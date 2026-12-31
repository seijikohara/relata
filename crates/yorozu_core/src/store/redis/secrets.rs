//! Hides the passwords in the text of commands.

use std::ops::Range;

use super::words::{Word, split};

/// Replaces a password.
const HIDDEN: &str = "<hidden>";
/// The settings of the server that contain a password.
const SECRET_SETTINGS: [&str; 6] = [
    "requirepass",
    "masterauth",
    "primaryauth",
    "tls-key-file-pass",
    "tls-client-key-file-pass",
    "sentinel-pass",
];
/// The first characters of the rules of `ACL SETUSER` that contain a password or its hash.
const SECRET_RULES: &[u8] = b"><#!";
/// The text before the arguments that a server repeats. It repeats only the first ones, so
/// the end of a password can be missing.
const REPEATED: &str = "with args beginning with";
/// The quotation marks of a server around an argument.
const MARKS: [char; 3] = ['\'', '`', '"'];

/// An option of a command, the number of its values, and whether the last value is a
/// password.
type Parameter = (&'static str, usize, bool);

const HELLO_OPTIONS: [Parameter; 2] = [("auth", 2, true), ("setname", 1, false)];
/// All words after `KEYS` are names of keys.
const MIGRATE_OPTIONS: [Parameter; 3] = [
    ("auth", 1, true),
    ("auth2", 2, true),
    ("keys", usize::MAX, false),
];
/// The words of `MIGRATE` until the name of the key. The next words are numbers, so they
/// cannot be options.
const MIGRATE_START: usize = 4;

/// Returns the text without passwords. The comments can contain old commands, so they lose
/// their passwords too.
pub(super) fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let is_before = |character: char| character == '#' || character.is_whitespace();
        let start = line.len() - line.trim_start_matches(is_before).len();
        let end = line.trim_end().len().max(start);
        let command = &line[start..end];
        masked.push_str(&line[..start]);
        match split(command) {
            Ok(words) => {
                let ranges = secrets(&words).into_iter().map(|word| word.range.clone());
                let mut position = 0;
                for range in merged(ranges.collect()) {
                    masked.push_str(&command[position..range.start]);
                    masked.push_str(HIDDEN);
                    position = range.end;
                }
                masked.push_str(&command[position..]);
            }
            // The user did not finish the line, so the position of a password is not certain.
            Err(_) => masked.push_str(&mask_unfinished(command)),
        }
        masked.push_str(&line[end..]);
    }
    masked
}

/// Hides everything after the name of a command that can contain a password.
fn mask_unfinished(command: &str) -> String {
    let (name, _) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    let can_have_secret = ["auth", "hello", "config", "acl", "migrate"]
        .iter()
        .any(|known| name.trim_matches(['"', '\'']).eq_ignore_ascii_case(known));
    if can_have_secret {
        format!("{name} {HIDDEN}")
    } else {
        command.to_owned()
    }
}

/// Hides the passwords of commands in a text of the server.
pub(super) fn hide<'a>(text: &str, commands: impl IntoIterator<Item = &'a [Word]>) -> String {
    let secrets = commands.into_iter().flat_map(secrets);
    hide_values(text, secrets.map(|word| word.bytes.as_slice()))
}

/// Hides values in a text of the server.
pub(super) fn hide_values<'a>(text: &str, values: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut values: Vec<String> = values
        .into_iter()
        .filter(|value| !value.is_empty())
        // An error has only one line, so the server replaces the line breaks.
        .map(|value| String::from_utf8_lossy(value).replace(['\r', '\n'], " "))
        .collect();
    if values.is_empty() {
        return text.to_owned();
    }
    // A short value can be a part of a longer one.
    values.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
    let start = text.find(REPEATED).unwrap_or(text.len());
    let mut text = text[..start].trim_end_matches([' ', ',']).to_owned();
    for value in values {
        if value.chars().nth(1).is_some() {
            text = text.replace(&value, HIDDEN);
        } else {
            // One character occurs in many words of the text.
            for mark in MARKS {
                let hidden = format!("{mark}{HIDDEN}{mark}");
                text = text.replace(&format!("{mark}{value}{mark}"), &hidden);
            }
        }
    }
    text
}

/// Sorts ranges, and joins the ones that overlap.
fn merged(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut().filter(|last| range.start < last.end) {
            Some(last) => last.end = last.end.max(range.end),
            None => merged.push(range),
        }
    }
    merged
}

/// Returns the passwords in the options of a command. The value of an option can have the
/// name of another option.
fn in_options<'a>(words: &'a [Word], options: &[Parameter]) -> Vec<&'a Word> {
    let mut found = Vec::new();
    let mut position = 0;
    while let Some(word) = words.get(position) {
        position += 1;
        let option = options.iter().find(|(name, ..)| word.is(name));
        if let Some((_, count, has_secret)) = option {
            let end = position.saturating_add(*count).min(words.len());
            // If a value is missing, the last word can still be the password.
            found.extend(words[position..end].last().filter(|_| *has_secret));
            position = end;
        }
    }
    found
}

/// Returns the passwords of a command.
fn secrets(words: &[Word]) -> Vec<&Word> {
    let Some(name) = words.first() else {
        return Vec::new();
    };
    let part = |keyword: &str| words.get(1).is_some_and(|word| word.is(keyword));
    if name.is("auth") {
        match words {
            [_, password] => vec![password],
            [_, _, rest @ ..] => rest.iter().collect(),
            _ => Vec::new(),
        }
    } else if name.is("hello") {
        in_options(&words[1..], &HELLO_OPTIONS)
    } else if name.is("migrate") {
        let options = words.get(MIGRATE_START..).unwrap_or_default();
        in_options(options, &MIGRATE_OPTIONS)
    } else if name.is("config") && part("set") {
        let settings = words.get(2..).unwrap_or_default().as_chunks::<2>().0.iter();
        settings
            .filter(|pair| SECRET_SETTINGS.iter().any(|name| pair[0].is(name)))
            .map(|pair| &pair[1])
            .collect()
    } else if name.is("acl") && part("setuser") {
        let rules = words.iter().skip(3);
        rules
            .filter(|rule| {
                let first = rule.bytes.first();
                first.is_some_and(|byte| SECRET_RULES.contains(byte))
            })
            .collect()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_disappears() {
        for (text, masked) in [
            ("AUTH pw", "AUTH <hidden>"),
            ("auth \"user\" 'p w'", "auth \"user\" <hidden>"),
            (
                "HELLO 3 AUTH user pw SETNAME a",
                "HELLO 3 AUTH user <hidden> SETNAME a",
            ),
            (
                "CONFIG SET maxmemory 1 RequirePass pw masterauth pw2",
                "CONFIG SET maxmemory 1 RequirePass <hidden> masterauth <hidden>",
            ),
            (
                "ACL SETUSER u on >pw <old #0a1b ~* +@all",
                "ACL SETUSER u on <hidden> <hidden> <hidden> ~* +@all",
            ),
            (
                "MIGRATE h 1 k 0 9 AUTH pw",
                "MIGRATE h 1 k 0 9 AUTH <hidden>",
            ),
            (
                "MIGRATE h 1 \"\" 0 9 AUTH2 u pw KEYS a",
                "MIGRATE h 1 \"\" 0 9 AUTH2 u <hidden> KEYS a",
            ),
            (
                "MIGRATE h 1 \"\" 0 9 COPY AUTH2 auth pw KEYS a auth b",
                "MIGRATE h 1 \"\" 0 9 COPY AUTH2 auth <hidden> KEYS a auth b",
            ),
            (
                "MIGRATE h 1 \"\" 0 9 AUTH2 u auth KEYS a",
                "MIGRATE h 1 \"\" 0 9 AUTH2 u <hidden> KEYS a",
            ),
            (
                "MIGRATE h 1 auth 0 9 AUTH pw",
                "MIGRATE h 1 auth 0 9 AUTH <hidden>",
            ),
            (
                "HELLO 3 SETNAME auth AUTH user pw",
                "HELLO 3 SETNAME auth AUTH user <hidden>",
            ),
            // The user forgot an argument.
            ("HELLO AUTH user pw", "HELLO AUTH user <hidden>"),
            ("HELLO 3 AUTH pw", "HELLO 3 AUTH <hidden>"),
            ("MIGRATE h 1 k 0 AUTH pw", "MIGRATE h 1 k 0 AUTH <hidden>"),
            ("AUTH \"not finished", "AUTH <hidden>"),
            (
                "\u{3000}CONFIG SET requirepass pw\u{a0}\nGET a",
                "\u{3000}CONFIG SET requirepass <hidden>\u{a0}\nGET a",
            ),
            ("\u{a0}# AUTH pw", "\u{a0}# AUTH <hidden>"),
            ("# AUTH pw", "# AUTH <hidden>"),
            (
                "GET a\r\n  AUTH pw\r\nGET b",
                "GET a\r\n  AUTH <hidden>\r\nGET b",
            ),
        ] {
            assert_eq!(mask(text), masked);
        }
    }

    #[test]
    fn a_text_of_the_server_has_no_password() {
        let hide = |text: &str, line: &str| {
            let words = split(line).unwrap();
            hide(text, [words.as_slice()])
        };
        let set = "CONFIG SET requirepass hunter2 masterauth hunter2-old";
        for (text, line, hidden) in [
            (
                "no 'hunter2' or hunter2-old",
                set,
                "no '<hidden>' or <hidden>",
            ),
            // The server repeats only the start of the password.
            (
                "unknown command 'CONFIG', with args beginning with: 'SET' 'requirepass' 'hunt",
                set,
                "unknown command 'CONFIG'",
            ),
            (
                "bad modifier '>pw'",
                "ACL SETUSER a >pw",
                "bad modifier '<hidden>'",
            ),
            ("bad 'p w'", r#"AUTH "p\nw""#, "bad '<hidden>'"),
            // One character and an empty value do not destroy the text.
            ("a bad value 'a'", "AUTH a", "a bad value '<hidden>'"),
            ("a bad value", "AUTH \"\"", "a bad value"),
            // A command without a password keeps the complete text.
            (
                "unknown command 'A', with args beginning with: 'b'",
                "A b",
                "unknown command 'A', with args beginning with: 'b'",
            ),
        ] {
            assert_eq!(hide(text, line), hidden);
        }
    }

    #[test]
    fn overlapping_ranges_become_one() {
        assert_eq!(merged(vec![5..9, 0..2, 1..3, 6..7]), [0..3, 5..9]);
    }

    #[test]
    fn another_text_stays() {
        for text in [
            "",
            "GET \"auth\"\n",
            "SET auth pw",
            "CONFIG GET requirepass",
            "ACL SETUSER >name on",
            "GET 'a",
            "HELLO 3",
            "AUTH",
        ] {
            assert_eq!(mask(text), text);
        }
    }

    /// Returns the same numbers in each run.
    fn random(seed: &mut u64) -> usize {
        // The constants of Knuth for a linear congruential generator.
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(*seed >> 33).unwrap()
    }

    #[test]
    fn no_line_stops_the_app() {
        let words = ["auth", "AUTH2", "keys", "setname", "x"];
        let mut seed = 1;
        for name in ["AUTH", "HELLO", "MIGRATE", "CONFIG SET", "ACL SETUSER"] {
            for _ in 0..20_000 {
                let count = random(&mut seed) % 11;
                let mut line = name.to_owned();
                for _ in 0..count {
                    line.push(' ');
                    line.push_str(words[random(&mut seed) % words.len()]);
                }
                assert!(mask(&line).starts_with(name), "{line}");
            }
        }
    }

    #[test]
    fn a_correct_line_never_shows_its_password() {
        let words = ["auth", "auth2", "keys", "setname", "copy", "x"];
        let mut seed = 1;
        for _ in 0..20_000 {
            let mut word = || words[random(&mut seed) % words.len()];
            let (key, user, name, other) = (word(), word(), word(), word());
            for line in [
                format!("MIGRATE h 1 {key} 0 9 COPY AUTH2 {user} secret REPLACE"),
                format!("MIGRATE h 1 {key} 0 9 AUTH secret COPY"),
                format!("MIGRATE h 1 \"\" 0 9 REPLACE AUTH2 {user} secret KEYS {key} {other}"),
                format!("HELLO 3 SETNAME {name} AUTH {user} secret"),
                format!("HELLO 3 AUTH {user} secret SETNAME {name}"),
            ] {
                assert_eq!(mask(&line), line.replace("secret", HIDDEN));
            }
        }
    }
}
