//! Decides which statements of a script run, and whether they are allowed.

use std::ops::Range;

use relata_sql::{
    Danger, Dialect, StatementKind, classify, find_dangers, split_statements, statement_at,
};

use crate::{Access, Engine, Statement};

/// A statement that the user wants to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptStatement {
    /// The position in the script, in bytes.
    pub range: Range<usize>,
    /// The statement for [`Session::run`](crate::Session::run).
    pub statement: Statement,
    /// The reasons to ask the user before the statement runs. The positions are
    /// in the script, in bytes.
    pub dangers: Vec<Danger>,
    /// Why the statement cannot run in a protected connection.
    pub refusal: Option<Refusal>,
    /// The number of the batch from 0. Only SQL Server has more than one batch,
    /// with `GO` between them.
    pub batch: usize,
    /// How often all statements of the batch run, one time after the other. The
    /// number is 1 except for a batch with a separator such as `GO 5`.
    pub repeat: u32,
}

/// Why a protected connection refuses a statement. The text is ready for the
/// user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum Refusal {
    /// The statement can change something.
    #[error(
        "This connection is protected, and the statement can change data. Allow changes before \
         you run the statement."
    )]
    Change,
    /// The statement controls a transaction. It could end the transaction that
    /// protects the data.
    #[error(
        "This connection is protected, so Relata controls the transactions. Allow changes before \
         you run the statement."
    )]
    Transaction,
}

/// Finds the statements that run for a selection in a script.
///
/// An empty selection is the position of the cursor, and gives the statement at
/// this position. Another selection gives the statements in the selected text,
/// so the user can run a part of a statement. The range of the complete script
/// gives all statements.
///
/// `allows_changes` is the result of
/// [`Connection::allows_changes`](crate::Connection::allows_changes). If one
/// statement has a refusal, run none of the statements. The text does not show
/// everything, for example the effect of a function of the user. A protected
/// connection therefore also stops changes on the server.
pub fn plan_script(
    engine: Engine,
    script: &str,
    selection: Range<usize>,
    allows_changes: bool,
) -> Vec<ScriptStatement> {
    let dialect = engine.dialect();
    let (start, parts) = if selection.is_empty() {
        let part = statement_at(dialect, script, selection.start);
        (0, part.into_iter().collect())
    } else {
        let selected = script.get(selection.clone()).unwrap_or_default();
        (selection.start, split_statements(dialect, selected))
    };
    parts
        .into_iter()
        .filter_map(|part| {
            let range = start + part.range.start..start + part.range.end;
            let text = script.get(range.clone())?;
            let kind = classify(dialect, text);
            let mut dangers = find_dangers(dialect, text);
            for danger in &mut dangers {
                danger.range = range.start + danger.range.start..range.start + danger.range.end;
            }
            Some(ScriptStatement {
                statement: Statement {
                    text: text.to_owned(),
                    access: access(kind),
                },
                dangers,
                refusal: if allows_changes { None } else { refusal(kind) },
                batch: part.batch,
                repeat: part.repeat,
                range,
            })
        })
        .collect()
}

fn access(kind: StatementKind) -> Access {
    match kind {
        StatementKind::Read => Access::Read,
        _ => Access::Write,
    }
}

fn refusal(kind: StatementKind) -> Option<Refusal> {
    match kind {
        StatementKind::Transaction => Some(Refusal::Transaction),
        kind => kind.may_write().then_some(Refusal::Change),
    }
}

impl Engine {
    /// Returns the language for the functions of `relata_sql`.
    pub fn dialect(self) -> Dialect {
        match self {
            Self::MySql => Dialect::MySql,
            Self::PostgreSql => Dialect::Postgres,
            Self::Sqlite => Dialect::Sqlite,
            Self::SqlServer => Dialect::SqlServer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "SELECT 1; -- one\nDELETE FROM 日本;\n\nCOMMIT";

    /// Returns the texts of the statements for a selection.
    fn texts(selection: Range<usize>) -> Vec<String> {
        plan_script(Engine::PostgreSql, SCRIPT, selection, true)
            .into_iter()
            .map(|item| {
                assert_eq!(SCRIPT[item.range], item.statement.text);
                item.statement.text
            })
            .collect()
    }

    #[test]
    fn the_cursor_selects_one_statement() {
        assert_eq!(texts(0..0), ["SELECT 1"]);
        assert_eq!(texts(20..20), ["DELETE FROM 日本"]);
        let end = SCRIPT.len();
        assert_eq!(texts(end..end), ["COMMIT"]);
        let blank = SCRIPT.find("\n\n").unwrap() + 1;
        assert_eq!(texts(blank..blank), [] as [&str; 0]);
    }

    #[test]
    fn a_selection_can_contain_a_part_of_a_statement() {
        assert_eq!(texts(0..SCRIPT.len()).len(), 3);
        let table = SCRIPT.find("FROM").unwrap();
        assert_eq!(texts(7..table), ["1", "DELETE"]);
        // The end is inside of a character, or after the script.
        assert_eq!(texts(0..table + 6), [] as [&str; 0]);
        assert_eq!(texts(0..1000), [] as [&str; 0]);
    }

    #[test]
    fn a_danger_has_its_position_in_the_script() {
        let all = plan_script(Engine::PostgreSql, SCRIPT, 0..SCRIPT.len(), true);
        assert_eq!(all[0].dangers, []);
        let danger = &all[1].dangers[0];
        assert_eq!(&SCRIPT[danger.range.clone()], "DELETE");
        assert!(all.iter().all(|item| item.refusal.is_none()));
        let access: Vec<Access> = all.iter().map(|item| item.statement.access).collect();
        assert_eq!(access, [Access::Read, Access::Write, Access::Write]);
    }

    #[test]
    fn a_protected_connection_refuses_changes_and_transactions() {
        let all = plan_script(Engine::PostgreSql, SCRIPT, 0..SCRIPT.len(), false);
        let refusals: Vec<_> = all.iter().map(|item| item.refusal).collect();
        assert_eq!(
            refusals,
            [None, Some(Refusal::Change), Some(Refusal::Transaction)]
        );
    }

    #[test]
    fn a_batch_of_sql_server_can_repeat() {
        let script = "SELECT 1\nGO 3\nSELECT 2";
        let all = plan_script(Engine::SqlServer, script, 0..script.len(), true);
        let batches: Vec<_> = all.iter().map(|item| (item.batch, item.repeat)).collect();
        assert_eq!(batches, [(0, 3), (1, 1)]);
    }

    /// Statements that hide a change. The server must not run them in a
    /// protected connection.
    #[test]
    fn a_hidden_change_is_refused() {
        let refused = |engine, script: &str| {
            let all = plan_script(engine, script, 0..script.len(), false);
            all.iter().any(|item| item.refusal.is_some())
        };
        for script in [
            "SELECT 1; DELETE FROM t",
            "COMMIT; DELETE FROM t",
            "SELECT 1 COMMIT DELETE FROM t",
            "SELECT * INTO copy FROM t",
            "WITH a AS (SELECT 1 AS id) DELETE FROM t WHERE id IN (SELECT id FROM a)",
            "EXEC('DELETE FROM t')",
            "EXEC sp_executesql N'DELETE FROM t'",
            "SELECT * FROM OPENROWSET('a', 'b', 'DELETE FROM t')",
            "IF 1 = 1 DELETE FROM t",
            "DECLARE @a int; SET @a = 1; DELETE FROM t",
            "SET IDENTITY_INSERT t ON",
            "SET NOCOUNT ON DELETE FROM t",
            "MERGE t USING s ON t.id = s.id WHEN MATCHED THEN DELETE;",
        ] {
            assert!(refused(Engine::SqlServer, script), "{script}");
        }
        assert!(!refused(Engine::SqlServer, "SELECT 'DELETE FROM t'"));
    }
}
