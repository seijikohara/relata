//! Compares the items of deletions with the versions that the user saw.
//!
//! A condition can compare the attributes that the user saw, but it cannot refuse other ones. A
//! deletion would also remove an attribute that another user added in the meantime.
//!
//! The comparison is a request of its own before the deletion. An attribute that arrives between
//! the two requests gets lost, because DynamoDB has no way to prevent it.

use serde_json::Value;

use super::{
    changes::{Draft, identity, key_fields},
    request::Read,
    table::list_at,
    value::read_item,
    work::Work,
};
use crate::{Data, Document, Error};

/// A deletion, and its position among all changes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Deletion<'a> {
    pub position: usize,
    pub draft: &'a Draft,
    /// The version that the user saw.
    pub seen: &'a Document,
}

impl Work<'_> {
    /// Returns the first deletion of an item that has more attributes than the user saw.
    ///
    /// The condition of each deletion finds the missing items and the different values.
    pub async fn find_extended<'a>(
        &self,
        table: &str,
        keys: &[String],
        deletions: &[Deletion<'a>],
    ) -> Result<Option<Deletion<'a>>, Error> {
        let wire_keys = deletions.iter().map(|deletion| &deletion.draft.request);
        let mut missing: Vec<Value> = wire_keys
            .map(|request| request["Delete"]["Key"].clone())
            .collect();
        let mut repetitions = 0;
        while !missing.is_empty() {
            if repetitions > 0 {
                // The server can have too much work.
                self.pause(repetitions - 1).await?;
            }
            repetitions += 1;
            let answer = self.read(&Read::items(table, &missing)).await?;
            let mut extended: Option<Deletion> = None;
            for item in list_at(&answer["Responses"], table) {
                let item = read_item(item, keys)?;
                let identity = identity(&key_fields(&item, keys));
                let deletion = deletions
                    .iter()
                    .find(|deletion| deletion.draft.identity == identity)
                    .ok_or_else(|| {
                        let text = "The server returned another item than the one to delete.";
                        Error::NotPossible(text.to_owned())
                    })?;
                let is_first =
                    extended.is_none_or(|extended| deletion.position < extended.position);
                if is_first && has_more(&item, &deletion.seen.value) {
                    extended = Some(*deletion);
                }
            }
            if extended.is_some() {
                return Ok(extended);
            }
            // An answer has a size limit, so the server can leave out some of the items.
            missing = list_at(&answer["UnprocessedKeys"][table], "Keys").to_vec();
        }
        Ok(None)
    }
}

/// Returns whether an item has an attribute that the user did not see.
fn has_more(item: &Data, seen: &Data) -> bool {
    let mut fields = item.fields().into_iter().flatten();
    fields.any(|(name, _)| seen.get(name).is_none())
}
