//! What a command does: whether it reads, what it can destroy, and why Yorozu refuses it.

mod extensions;

use std::collections::BTreeMap;

use redis::Value;

use super::{reply::text, words::Word};
use crate::Access;

/// The commands that read, but have no mark in the table of the server. The server has the
/// mark only for commands that read keys. An empty list allows the complete command.
const HARMLESS: [(&str, &[&str]); 20] = [
    // They answer with their argument, or with the state of the server.
    ("ping", &[]),
    ("echo", &[]),
    ("info", &[]),
    ("time", &[]),
    ("lastsave", &[]),
    ("role", &[]),
    ("lolwut", &[]),
    // They describe the commands, the channels, and the modules.
    ("command", &[]),
    ("pubsub", &[]),
    ("module", &["list", "help"]),
    // The other parts of the commands change the server or its statistics.
    (
        "acl",
        &[
            "whoami", "list", "users", "getuser", "cat", "log", "genpass", "dryrun", "help",
        ],
    ),
    (
        "client",
        &[
            "list",
            "info",
            "id",
            "getname",
            "getredir",
            "trackinginfo",
            "help",
        ],
    ),
    (
        "cluster",
        &[
            "info",
            "nodes",
            "slots",
            "shards",
            "keyslot",
            "countkeysinslot",
            "getkeysinslot",
            "myid",
            "myshardid",
            "links",
            "replicas",
            "slaves",
            "slot-stats",
            "help",
        ],
    ),
    ("config", &["get", "help"]),
    ("function", &["list", "stats", "dump", "help"]),
    (
        "latency",
        &["doctor", "graph", "histogram", "history", "latest", "help"],
    ),
    ("script", &["exists", "help"]),
    ("slowlog", &["get", "len", "help"]),
    (
        "memory",
        &["doctor", "stats", "malloc-stats", "usage", "help"],
    ),
    ("object", &["help"]),
];

/// The commands that read keys, for a server that hides its table.
const READING: &str = "bitcount bitpos dbsize dump exists expiretime get getbit getrange hexists \
                       hget hgetall hkeys hlen hmget hscan hstrlen hvals keys lindex llen lpos \
                       lrange mget object pexpiretime pttl randomkey scan scard sdiff sinter \
                       sismember smembers smismember sscan strlen sunion ttl type xinfo xlen \
                       xpending xrange xread xrevrange zcard zcount zmscore zrange zrangebyscore \
                       zrank zrevrange zrevrank zscan zscore";

/// The commands that are changes in spite of their names and their marks. The server stops
/// only the scripts that change keys. It does not stop `CLUSTER FORGET`, `SLOWLOG RESET`, or
/// `MEMORY PURGE` in a script.
const READING_SCRIPTS: [&str; 3] = ["eval_ro", "evalsha_ro", "fcall_ro"];

/// What a command does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Rating {
    pub access: Access,
    /// What the command can destroy.
    pub danger: Option<&'static str>,
    /// Why Yorozu does not send the command.
    pub refusal: Option<&'static str>,
}

/// The commands of a server.
#[derive(Debug)]
pub(super) struct CommandTable {
    /// The commands by their names in lower case.
    commands: BTreeMap<String, Command>,
    /// Whether the server supplied the table.
    is_complete: bool,
}

#[derive(Debug, Default)]
struct Command {
    is_reading: bool,
    /// The parts of a command such as `CONFIG`, and whether they read.
    parts: BTreeMap<String, bool>,
}

impl CommandTable {
    /// Reads the answer of `COMMAND`. Returns the built-in table if the server gave none.
    pub fn read(answer: Option<&Value>) -> Self {
        let commands: BTreeMap<String, Command> = match answer {
            Some(Value::Array(rows)) => rows.iter().filter_map(command).collect(),
            _ => BTreeMap::new(),
        };
        if commands.is_empty() {
            return Self::built_in();
        }
        Self {
            commands,
            is_complete: true,
        }
    }

    fn built_in() -> Self {
        let names = READING.split_whitespace().chain(extensions::reading());
        let reading = names.map(|name| {
            let command = Command {
                is_reading: true,
                parts: BTreeMap::new(),
            };
            (name.to_owned(), command)
        });
        let harmless = harmless().map(|(name, parts)| {
            let command = Command {
                is_reading: parts.is_empty(),
                parts: parts
                    .iter()
                    .map(|part| ((*part).to_owned(), true))
                    .collect(),
            };
            (name.to_owned(), command)
        });
        // The commands for keys count if a name is in both lists.
        Self {
            commands: harmless.chain(reading).collect(),
            is_complete: false,
        }
    }

    /// Returns whether the server has the command, or `None` if the server hides its table.
    pub fn has(&self, name: &str) -> Option<bool> {
        self.is_complete
            .then(|| self.commands.contains_key(&name.to_ascii_lowercase()))
    }

    /// Returns the names of the commands in lower case.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.commands.keys().map(String::as_str)
    }

    /// Returns the names of the parts of a command in lower case.
    pub fn parts(&self, name: &str) -> Vec<&str> {
        let own = self
            .commands
            .get(name)
            .into_iter()
            .flat_map(|command| command.parts.keys().map(String::as_str));
        let known = harmless()
            .filter(|(command, _)| *command == name)
            .flat_map(|(_, parts)| parts.iter().copied());
        let mut parts: Vec<&str> = own.chain(known).collect();
        parts.sort_unstable();
        parts.dedup();
        parts
    }

    /// Rates one command. A command is a change unless it reads for certain.
    pub fn rate(&self, words: &[Word]) -> Rating {
        let name = lower(words.first());
        let part = lower(words.get(1));
        let refusal = refusal(&name, &part);
        // The app has to show the refusal, not the question about a change.
        let access = if refusal.is_some() || self.reads(&name, &part, words) {
            Access::Read
        } else {
            Access::Write
        };
        Rating {
            access,
            danger: danger(&name, &part, words, access),
            refusal,
        }
    }

    fn reads(&self, name: &str, part: &str, words: &[Word]) -> bool {
        // The command deletes the log.
        if name == "acl" && part == "log" && words.get(2).is_some_and(|word| word.is("reset")) {
            return false;
        }
        if READING_SCRIPTS.contains(&name) {
            return false;
        }
        if extensions::is_extension(name) {
            let has_mark = !self.is_complete || self.has_mark(name, part);
            return has_mark && extensions::reads(name, part);
        }
        let is_harmless = harmless()
            .any(|(known, parts)| known == name && (parts.is_empty() || parts.contains(&part)));
        is_harmless || self.has_mark(name, part)
    }

    /// Returns whether the table marks a command or its part as reading.
    fn has_mark(&self, name: &str, part: &str) -> bool {
        self.commands.get(name).is_some_and(|command| {
            if command.parts.is_empty() {
                command.is_reading
            } else {
                command.parts.get(part).copied().unwrap_or_default()
            }
        })
    }
}

fn harmless() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    HARMLESS.into_iter()
}

fn lower(word: Option<&Word>) -> String {
    let bytes = word.map_or(&[][..], |word| word.bytes.as_slice());
    String::from_utf8_lossy(bytes).to_ascii_lowercase()
}

/// Reads a row of the table: the name, the number of arguments, the flags, and, since
/// version 7, the parts at the position 9.
fn command(row: &Value) -> Option<(String, Command)> {
    let Value::Array(columns) = row else {
        return None;
    };
    let name = text(columns.first()?)?.to_ascii_lowercase();
    let flags: Vec<String> = match columns.get(2)? {
        Value::Array(flags) | Value::Set(flags) => flags.iter().filter_map(text).collect(),
        _ => return None,
    };
    let has = |flag: &str| flags.iter().any(|item| item == flag);
    let parts = match columns.get(9) {
        Some(Value::Array(parts) | Value::Set(parts)) => parts
            .iter()
            .filter_map(command)
            .map(|(part, command)| {
                let part = part.rsplit('|').next().unwrap_or_default().to_owned();
                (part, command.is_reading)
            })
            .collect(),
        _ => BTreeMap::new(),
    };
    let command = Command {
        is_reading: has("readonly") && !has("write"),
        parts,
    };
    Some((name, command))
}

/// Explains why a command does not fit a console, and what to do instead.
fn refusal(name: &str, part: &str) -> Option<&'static str> {
    Some(match (name, part) {
        (
            "subscribe" | "psubscribe" | "ssubscribe" | "unsubscribe" | "punsubscribe"
            | "sunsubscribe",
            _,
        ) => "Yorozu does not show the messages of channels. Use redis-cli to read them.",
        ("monitor", _) => {
            "MONITOR has no end, and it slows the server. Use SLOWLOG GET to find slow commands."
        }
        ("sync" | "psync" | "replconf", _) => {
            "Only a replica can use the command. Use INFO replication to see the replicas."
        }
        ("select", _) => "Choose the database above the editor.",
        ("auth" | "hello", _) => {
            "Yorozu signs in with the settings of the connection. Change the user in the settings."
        }
        ("quit" | "reset", _) => {
            "Yorozu controls its connections. Close the connection in the window instead."
        }
        ("client", "reply") => "Yorozu needs every answer of the server. Run the command alone.",
        ("client", "tracking" | "caching") => {
            "Yorozu keeps no copies of the values. Read the key again to see a new value."
        }
        ("script", "debug") => {
            "The debugger needs a terminal. Use redis-cli with the option --ldb to debug a script."
        }
        ("watch" | "unwatch", _) => {
            "Yorozu can use another connection for the next command. Use a script with EVAL to \
             check a value before a change."
        }
        ("exec" | "discard", _) => {
            "The command needs a line with MULTI before it. Select all lines from MULTI to EXEC."
        }
        _ => return None,
    })
}

/// Returns what a command can destroy.
fn danger(name: &str, part: &str, words: &[Word], access: Access) -> Option<&'static str> {
    Some(match (name, part) {
        ("flushall", _) => "The command deletes all keys of all databases.",
        ("flushdb", _) => "The command deletes all keys of the database.",
        ("shutdown", _) => "The command stops the server for all users.",
        ("config", "set") => "The command changes a setting of the server for all users.",
        ("ft.config", "set") => {
            "The command changes a setting of the search extension for all users."
        }
        ("config", "rewrite") => "The command replaces the configuration file of the server.",
        ("swapdb", _) => "The command exchanges the keys of two databases for all users.",
        ("replicaof" | "slaveof", _) => {
            "The command changes the replication. A server that becomes a replica deletes its keys."
        }
        ("script", "flush") => "The command deletes the stored scripts of all users.",
        ("function", "flush") => "The command deletes all functions of the server.",
        ("debug", _) => "The command can stop the server or damage its data.",
        ("migrate", _) => "The command moves keys to another server, and deletes them here.",
        ("restore", _) if words.iter().skip(4).any(|word| word.is("replace")) => {
            "The command replaces the key if it exists."
        }
        ("cluster", _) if access == Access::Write => {
            "The command changes the cluster for all users."
        }
        ("keys", _) => {
            "The server examines all keys at once, and all other users wait. Use SCAN instead."
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
