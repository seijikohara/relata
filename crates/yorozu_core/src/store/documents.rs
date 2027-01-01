//! The documents of a collection, and the parts of a graph.

use std::time::Duration;

use super::{ChangePlan, ChangeReport, Mark, Permit, Place};
use crate::{Control, Data, Direction, Error, Fields, SyntaxProblem};

/// The documents to read, and their order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentQuery {
    /// The condition in the language of the database. An empty text selects everything.
    pub filter: String,
    /// The fields for the order, the most important one first. An empty list gives the
    /// order of the database.
    pub sort: Vec<(String, Direction)>,
    /// The number of documents of a page.
    pub page_size: usize,
}

/// A document, a node, or a relationship.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    /// Identifies the document in its place, for example the value of `_id`.
    pub id: Data,
    /// The content: [`Data::Object`], [`Data::Node`], or [`Data::Relationship`].
    pub value: Data,
    /// The version that the server gave the content. The text is `None` if the server
    /// has no versions.
    pub version: Option<String>,
}

/// A part of the documents of a query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPage {
    /// The documents.
    pub documents: Vec<Document>,
    /// Where the next page starts, or `None` for the last page.
    pub next: Option<Mark>,
    /// The time that the server and the network needed.
    pub elapsed: Duration,
}

/// A change of one document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentChange {
    /// Adds a document with the content of [`Documents::settle`]. A node or a relationship of
    /// the value has no identifier.
    Insert(Data),
    /// Replaces the content of a document.
    Replace {
        /// The document that the user saw.
        before: Document,
        /// The new content. It has the same identifier.
        after: Data,
    },
    /// Removes the document that the user saw.
    Delete(Document),
}

/// Reads and changes the documents of a [`Place`].
pub trait Documents: Send + Sync {
    /// Returns a short condition as an example for an empty field.
    fn example(&self, place: &Place) -> String;

    /// Checks the condition of a query without the server.
    ///
    /// # Errors
    ///
    /// Returns the position and the reason if the text is not a condition.
    fn check(&self, filter: &str) -> Result<(), SyntaxProblem>;

    /// Reads a page. `after` is the value of [`DocumentPage::next`] of the previous page.
    ///
    /// # Errors
    ///
    /// Returns an error if the condition is not valid or if the server rejects it.
    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error>;

    /// Counts the documents of a condition.
    ///
    /// # Errors
    ///
    /// Returns an error if the condition is not valid or if the server rejects it.
    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error>;

    /// Replaces the parts of a new content that get their value only once, for example
    /// `ObjectId()` or the current time. The caller settles a content before it creates a
    /// [`DocumentChange`], so the plan, the change, and its reversal contain the same value.
    ///
    /// `is_new` tells that the content is for [`DocumentChange::Insert`]. A new document then
    /// gets its identifier if the database needs one before the change.
    ///
    /// # Errors
    ///
    /// Returns an error if the content is not valid for the database.
    fn settle(&self, content: Data, is_new: bool) -> Result<Data, Error> {
        let _ = is_new;
        Ok(content)
    }

    /// Returns the content for a copy of a document. The copy has no values that the document
    /// shares with other ones.
    fn copy(&self, place: &Place, content: &Data) -> Data {
        let _ = place;
        content.clone()
    }

    /// Returns whether the server compares the complete document before an update. By default, the
    /// server compares only the fields that differ.
    fn compares_document(&self, before: &Document, after: &Data) -> bool {
        let _ = (before, after);
        false
    }

    /// Writes the commands of the changes.
    ///
    /// # Errors
    ///
    /// Returns an error if the place does not support one of the changes.
    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error>;

    /// Performs the changes. A change of a document fails if another user changed the
    /// same fields after the user read them. If [`Self::compares_document`] returns `true`, the
    /// change also fails after a change of another field.
    ///
    /// # Errors
    ///
    /// Returns an error if the server performed nothing. If the plan is not atomic, the error
    /// belongs to the first change. All other failures are a part of the report.
    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error>;
}

impl Document {
    /// Returns the named values of the content.
    pub fn fields(&self) -> &[(String, Data)] {
        self.value.fields().map_or(&[], Fields::as_slice)
    }
}
