//! Measures the functions with a script of about 1 MB.
//!
//! Run `cargo run --release --package relata_sql --example measure`.

use std::{hint::black_box, time::Instant};

use relata_sql::{
    Dialect, FormatOptions, LineState, classify, complete, find_dangers, format, split_statements,
    statement_at, tokenize, tokenize_line,
};

const STATEMENT: &str = "SELECT u.id, u.name, COUNT(*) AS total -- the orders\n\
    FROM users u LEFT JOIN orders o ON o.user_id = u.id AND o.state <> 'it''s'\n\
    WHERE u.id IN (SELECT id FROM active WHERE since > '2024-01-01') GROUP BY u.id, u.name;\n";
const SCRIPT_SIZE: usize = 1_000_000;

fn main() {
    let script = STATEMENT.repeat(SCRIPT_SIZE / STATEMENT.len());
    let rows = "(1, 'a value', NULL), ".repeat(SCRIPT_SIZE / 22);
    let insert = format!("INSERT INTO t VALUES {rows}(1, 'a value', NULL)");
    let middle = script.len() / 2 / STATEMENT.len() * STATEMENT.len() + 9;
    let options = FormatOptions::default();
    for dialect in Dialect::ALL {
        println!("{dialect:?}");
        measure("tokenize", || tokenize(dialect, &script).len());
        measure("tokenize_line, all lines", || {
            let mut state = LineState::default();
            let mut count = 0;
            for line in script.split_inclusive('\n') {
                let (tokens, next) = tokenize_line(dialect, line, &state);
                count += tokens.len();
                state = next;
            }
            count
        });
        measure("split_statements", || {
            split_statements(dialect, &script).len()
        });
        measure("statement_at", || {
            statement_at(dialect, &script, middle).is_some()
        });
        measure("complete", || {
            complete(dialect, &script, middle).tables.len()
        });
        measure("format", || format(dialect, &script, &options).len());
        measure("classify, one statement", || classify(dialect, STATEMENT));
        measure("classify, one long INSERT", || classify(dialect, &insert));
        measure("find_dangers, one long INSERT", || {
            find_dangers(dialect, &insert).len()
        });
        measure("format, one long INSERT", || {
            format(dialect, &insert, &options).len()
        });
    }
}

fn measure<T>(name: &str, run: impl Fn() -> T) {
    let start = Instant::now();
    black_box(run());
    let milliseconds = start.elapsed().as_secs_f64() * 1_000.0;
    println!("  {name}: {milliseconds:.3} ms");
}
