use super::*;
use crate::store::redis::words::split;

fn row(name: &str, flags: &[&str], parts: Vec<Value>) -> Value {
    let flags = flags.iter().map(|flag| Value::SimpleString((*flag).into()));
    Value::Array(vec![
        Value::BulkString(name.into()),
        Value::Int(2),
        Value::Set(flags.collect()),
        Value::Int(1),
        Value::Int(1),
        Value::Int(1),
        Value::Set(Vec::new()),
        Value::Array(Vec::new()),
        Value::Array(Vec::new()),
        Value::Array(parts),
    ])
}

fn table() -> CommandTable {
    let config = vec![
        row("config|get", &["admin"], Vec::new()),
        row("config|set", &["admin"], Vec::new()),
    ];
    let xinfo = vec![row("xinfo|stream", &["readonly"], Vec::new())];
    let answer = Value::Array(vec![
        row("get", &["readonly", "fast"], Vec::new()),
        row("set", &["write", "denyoom"], Vec::new()),
        row("keys", &["readonly"], Vec::new()),
        row("eval", &["noscript"], Vec::new()),
        row("eval_ro", &["noscript", "readonly"], Vec::new()),
        row("config", &[], config),
        row("xinfo", &[], xinfo),
        row("odd", &["readonly", "write"], Vec::new()),
    ]);
    CommandTable::read(Some(&answer))
}

fn rate(table: &CommandTable, line: &str) -> Rating {
    table.rate(&split(line).unwrap())
}

#[test]
fn only_a_command_that_reads_for_certain_is_a_reader() {
    let table = table();
    for line in [
        "GET a",
        "get a",
        "\"GET\" a",
        "KEYS *",
        "EVAL_RO x 0",
        "XINFO STREAM s",
        "PING",
        "INFO",
        "CONFIG GET maxmemory",
        "CLIENT LIST",
        "SLOWLOG GET",
        "MEMORY USAGE a",
        "ACL WHOAMI",
        "ACL LOG",
    ] {
        assert_eq!(rate(&table, line).access, Access::Read, "{line}");
    }
    for line in [
        "SET a 1",
        "EVAL x 0",
        "CONFIG SET a 1",
        "CONFIG",
        "XINFO UNKNOWN",
        "ODD",
        "UNKNOWN",
        "PUBLISH a b",
        "CLIENT KILL ID 1",
        "MEMORY PURGE",
        "ACL LOG RESET",
        "SLOWLOG RESET",
        "\"\"",
    ] {
        assert_eq!(rate(&table, line).access, Access::Write, "{line}");
    }
}

#[test]
fn a_server_without_a_table_gets_the_built_in_one() {
    for answer in [None, Some(Value::Array(Vec::new())), Some(Value::Nil)] {
        let table = CommandTable::read(answer.as_ref());
        assert_eq!(table.has("get"), None);
        for line in [
            "GET a",
            "HGETALL h",
            "PING",
            "CONFIG GET a",
            "OBJECT ENCODING a",
        ] {
            assert_eq!(rate(&table, line).access, Access::Read, "{line}");
        }
        for line in ["SET a 1", "SORT a STORE b", "EVAL_RO x 0", "GETDEL a"] {
            assert_eq!(rate(&table, line).access, Access::Write, "{line}");
        }
    }
    assert_eq!(table().has("GET"), Some(true));
    assert_eq!(table().has("JSON.SET"), Some(false));
}

#[test]
fn a_command_that_does_not_fit_has_an_explanation() {
    let table = table();
    for line in [
        "SUBSCRIBE a",
        "monitor",
        "PSYNC a 1",
        "SELECT 1",
        "AUTH x",
        "HELLO 3",
        "RESET",
        "QUIT",
        "CLIENT REPLY OFF",
        "CLIENT TRACKING ON",
        "WATCH a",
        "EXEC",
    ] {
        let rating = rate(&table, line);
        assert!(rating.refusal.is_some(), "{line}");
        assert_eq!(rating.access, Access::Read, "{line}");
    }
    assert_eq!(rate(&table, "GET a").refusal, None);
    let refusal = rate(&table, "SELECT 1").refusal.unwrap();
    assert_eq!(refusal, "Choose the database above the editor.");
}

#[test]
fn a_command_that_destroys_has_a_danger() {
    let table = table();
    for line in [
        "FLUSHALL",
        "flushdb ASYNC",
        "SHUTDOWN",
        "CONFIG SET a 1",
        "CONFIG REWRITE",
        "SWAPDB 0 1",
        "REPLICAOF NO ONE",
        "SCRIPT FLUSH",
        "FUNCTION FLUSH",
        "DEBUG SLEEP 1",
        "MIGRATE h 1 k 0 1",
        "RESTORE k 0 x REPLACE",
        "CLUSTER RESET",
        "KEYS *",
    ] {
        assert!(rate(&table, line).danger.is_some(), "{line}");
    }
    for line in [
        "CLUSTER INFO",
        "RESTORE replace 0 x",
        "CONFIG GET a",
        "DEL a",
    ] {
        assert_eq!(rate(&table, line).danger, None, "{line}");
    }
}
