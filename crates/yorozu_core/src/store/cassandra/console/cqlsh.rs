//! Explains the commands that belong to the program cqlsh, not to the server.

use super::script::Words;

const IN_TERMINAL: &str = "Run the command with cqlsh in a terminal.";
const NOT_NECESSARY: &str = "Yorozu needs no such command.";
/// The commands, and what the user can do instead.
const COMMANDS: [(&str, &str); 15] = [
    ("capture", IN_TERMINAL),
    ("clear", NOT_NECESSARY),
    (
        "consistency",
        "Yorozu always uses the consistency LOCAL_QUORUM.",
    ),
    ("copy", IN_TERMINAL),
    ("exit", NOT_NECESSARY),
    ("expand", "Yorozu shows each result as a table."),
    (
        "help",
        "The documentation of Apache Cassandra describes the statements.",
    ),
    (
        "login",
        "Change the user in the settings of the connection.",
    ),
    (
        "paging",
        "Yorozu reads a large result in parts, and stops at the limit of the console.",
    ),
    ("quit", NOT_NECESSARY),
    (
        "serial",
        "Yorozu always uses the serial consistency LOCAL_SERIAL.",
    ),
    (
        "show",
        "Run SELECT release_version, cql_version FROM system.local to see the versions.",
    ),
    (
        "source",
        "Copy the statements of the file into the console, and run them.",
    ),
    ("tracing", IN_TERMINAL),
    (
        "use",
        "Open the keyspace in the list, or write the keyspace before the table, such as \
         shop.orders.",
    ),
];

/// Returns why Yorozu does not send a command, and what the user can do instead.
pub(super) fn refusal(words: &Words<'_>) -> Option<String> {
    let (command, proposal) = COMMANDS.iter().find(|(command, _)| words.is(0, command))?;
    Some(match *command {
        "use" => format!("The console has no statement USE. {proposal}"),
        "serial" => {
            format!("SERIAL CONSISTENCY is a command of cqlsh, not of the server. {proposal}")
        }
        _ => format!(
            "{} is a command of cqlsh, not of the server. {proposal}",
            command.to_uppercase()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_of_cqlsh_has_a_proposal() {
        for (text, parts) in [
            ("CONSISTENCY QUORUM", ["CONSISTENCY is", "LOCAL_QUORUM"]),
            (
                "serial consistency serial",
                ["SERIAL CONSISTENCY is", "LOCAL_SERIAL"],
            ),
            ("-- a\nCopy a TO 'b'", ["COPY is", "terminal"]),
            ("TRACING ON", ["TRACING is", "terminal"]),
            ("PAGING 10", ["PAGING is", "limit"]),
            ("EXPAND ON", ["EXPAND is", "table"]),
            ("SOURCE 'a'", ["SOURCE is", "file"]),
            ("CAPTURE 'a'", ["CAPTURE is", "terminal"]),
            ("SHOW VERSION", ["SHOW is", "release_version"]),
            ("LOGIN ann 's3cret'", ["LOGIN is", "settings"]),
            ("CLEAR", ["CLEAR is", "needs no"]),
            ("EXIT", ["EXIT is", "needs no"]),
            ("HELP", ["HELP is", "documentation"]),
            ("use shop", ["USE", "shop.orders"]),
        ] {
            let refusal = refusal(&Words::new(text)).unwrap();
            assert!(parts.iter().all(|part| refusal.contains(part)), "{refusal}");
            assert!(!refusal.contains("s3cret"));
        }
        for text in [
            "",
            "SELECT 1",
            "\"USE\" a",
            "INSERT INTO use (a) VALUES (1)",
        ] {
            assert_eq!(refusal(&Words::new(text)), None);
        }
    }
}
