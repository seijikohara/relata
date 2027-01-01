//! Performs changes in one transaction.

use std::collections::HashSet;

use super::{
    ChangeReport, DocumentChange, Neo4jStore, Place,
    answer::plural,
    changes::{Draft, drafts, undo},
    message::{Effect, Statement},
    transaction::Transaction,
    work::Work,
};
use crate::{Access, Control, Data, Error};

impl Neo4jStore {
    /// Performs all changes or none.
    pub fn perform(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let drafts = drafts(place, changes)?;
        let mut results = Vec::new();
        if drafts.iter().any(Option::is_some) {
            let database = self.database(Some(place));
            results = self.api.run(control, Access::Write, async |work| {
                if !work.version().has_transactions() {
                    return Err(Error::NotPossible(
                        "Yorozu needs Neo4j 5.26 or later to change nodes and relationships. \
                         Write the statements in a console instead."
                            .to_owned(),
                    ));
                }
                let transaction = Transaction::begin(work, database).await?;
                match send(work, &transaction, &drafts).await {
                    Ok(results) => transaction.commit().await.map(|()| results),
                    Err(error) => {
                        transaction.roll_back().await;
                        Err(error)
                    }
                }
            })?;
        }
        Ok(ChangeReport {
            applied: changes.len(),
            failure: None,
            refused: None,
            undo: undo(changes, &results),
        })
    }
}

/// Sends the statements. Returns the content after each change.
///
/// The server compares the old values before it locks a node, and the lock can wait for the
/// end of another transaction. So the values need another comparison after the change. It
/// uses a transaction of its own, because the open one sees its own changes. The result
/// stays true until the end of the open transaction, because of the lock.
async fn send(
    work: &Work<'_>,
    transaction: &Transaction<'_>,
    drafts: &[Option<Draft>],
) -> Result<Vec<Option<Data>>, Error> {
    let mut results = Vec::with_capacity(drafts.len());
    let mut locked = HashSet::new();
    for draft in drafts {
        let Some(draft) = draft else {
            results.push(None);
            continue;
        };
        if let Some(target) = &draft.target
            && target.is_deleted_node
        {
            check_relationships(transaction, &target.id).await?;
        }
        let rows = transaction.rows(&draft.change.statement()?).await?;
        let value = rows.into_iter().next().and_then(|mut row| row.pop());
        let value = value.ok_or_else(|| draft.on_missing.clone())?;
        if let Some(target) = &draft.target
            && locked.insert(target.id.as_str())
        {
            // The mode for changes selects the server of a cluster with the last changes.
            let check = Statement {
                effect: Effect::Nothing,
                ..target.check.statement()?
            };
            if work.rows(transaction.database, &check).await?.is_empty() {
                return Err(draft.on_missing.clone());
            }
        }
        let is_content = matches!(value, Data::Node(_) | Data::Relationship(_));
        results.push(is_content.then_some(value));
    }
    Ok(results)
}

/// Explains why the server would not delete a node.
async fn check_relationships(transaction: &Transaction<'_>, id: &str) -> Result<(), Error> {
    let text = "MATCH (n) WHERE elementId(n) = $id RETURN COUNT { (n)--() } AS count";
    let rows = transaction
        .rows(&Statement::read(text).with("id", id))
        .await?;
    let count = rows.first().and_then(|row| row.first()?.as_integer());
    match count.and_then(|count| u64::try_from(count).ok()) {
        None | Some(0) => Ok(()),
        Some(count) => Err(Error::NotPossible(format!(
            "The node has {}. Delete {} first, or run DETACH DELETE in a console.",
            plural(count, "relationship", "relationships"),
            if count == 1 { "it" } else { "them" }
        ))),
    }
}
