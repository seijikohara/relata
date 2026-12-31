//! Hides the passwords in the text of commands.

use std::ops::Range;

use super::words::{Word, split};

/// Replaces a password.
const HIDDEN: &str = "***";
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

/// Returns the text without passwords. The comments can contain old commands, so they lose
/// their passwords too.
pub(super) fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let start = line.len() - line.trim_start_matches(['#', ' ', '\t']).len();
        let end = line.trim_end().len().max(start);
        let command = &line[start..end];
        masked.push_str(&line[..start]);
        match split(command) {
            Ok(words) => {
                let mut position = 0;
                for range in secrets(&words) {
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

/// Returns the positions of the passwords.
fn secrets(words: &[Word]) -> Vec<Range<usize>> {
    let Some(name) = words.first() else {
        return Vec::new();
    };
    let part = |keyword: &str| words.get(1).is_some_and(|word| word.is(keyword));
    // Returns the password after a keyword and some more words.
    let after = |keyword: &str, distance: usize| {
        let position = words.iter().skip(1).position(|word| word.is(keyword));
        position.and_then(|position| words.get(position + 1 + distance))
    };
    let found: Vec<&Word> = if name.is("auth") {
        match words {
            [_, password] => vec![password],
            [_, _, rest @ ..] => rest.iter().collect(),
            _ => Vec::new(),
        }
    } else if name.is("hello") {
        after("auth", 2).into_iter().collect()
    } else if name.is("migrate") {
        let passwords = [after("auth", 1), after("auth2", 2)];
        passwords.into_iter().flatten().collect()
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
    };
    found.into_iter().map(|word| word.range.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_disappears() {
        for (text, masked) in [
            ("AUTH pw", "AUTH ***"),
            ("auth \"user\" 'p w'", "auth \"user\" ***"),
            (
                "HELLO 3 AUTH user pw SETNAME a",
                "HELLO 3 AUTH user *** SETNAME a",
            ),
            (
                "CONFIG SET maxmemory 1 RequirePass pw masterauth pw2",
                "CONFIG SET maxmemory 1 RequirePass *** masterauth ***",
            ),
            (
                "ACL SETUSER u on >pw <old #0a1b ~* +@all",
                "ACL SETUSER u on *** *** *** ~* +@all",
            ),
            ("MIGRATE h 1 k 0 9 AUTH pw", "MIGRATE h 1 k 0 9 AUTH ***"),
            (
                "MIGRATE h 1 \"\" 0 9 AUTH2 u pw KEYS a",
                "MIGRATE h 1 \"\" 0 9 AUTH2 u *** KEYS a",
            ),
            (
                "MIGRATE h 1 \"\" 0 9 COPY AUTH2 auth pw KEYS a auth b",
                "MIGRATE h 1 \"\" 0 9 COPY AUTH2 auth *** KEYS a auth b",
            ),
            (
                "MIGRATE h 1 \"\" 0 9 AUTH2 u auth KEYS a",
                "MIGRATE h 1 \"\" 0 9 AUTH2 u *** KEYS a",
            ),
            (
                "MIGRATE h 1 auth 0 9 AUTH pw",
                "MIGRATE h 1 auth 0 9 AUTH ***",
            ),
            (
                "HELLO 3 SETNAME auth AUTH user pw",
                "HELLO 3 SETNAME auth AUTH user ***",
            ),
            // The user forgot an argument.
            ("HELLO AUTH user pw", "HELLO AUTH user ***"),
            ("HELLO 3 AUTH pw", "HELLO 3 AUTH ***"),
            ("MIGRATE h 1 k 0 AUTH pw", "MIGRATE h 1 k 0 AUTH ***"),
            ("AUTH \"not finished", "AUTH ***"),
            (
                "\u{3000}CONFIG SET requirepass pw\u{a0}\nGET a",
                "\u{3000}CONFIG SET requirepass ***\u{a0}\nGET a",
            ),
            ("\u{a0}# AUTH pw", "\u{a0}# AUTH ***"),
            ("# AUTH pw", "# AUTH ***"),
            (
                "GET a\r\n  AUTH pw\r\nGET b",
                "GET a\r\n  AUTH ***\r\nGET b",
            ),
        ] {
            assert_eq!(mask(text), masked);
        }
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
