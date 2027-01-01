//! Reads the documents in pages.

use std::{mem, time::Instant};

use super::{
    ChangePlan, ChangeReport, Document, DocumentChange, DocumentPage, DocumentQuery, Documents,
    Mark, Permit, Place, SearchStore,
    changes::{self, write_changes},
    failure, filter, json, mapping,
    request::{self, Read},
    work::Work,
};
use crate::{Access, Control, Data, Direction, Error, SyntaxProblem};

/// The largest number of documents that a search returns or skips. It is the default of the
/// setting `index.max_result_window`.
const MAX_WINDOW: usize = 10_000;
/// The explanation for the end of a list without a point in time.
const WINDOW_END: &str = "The server returns only the first 10,000 documents of this list. Use a \
                          narrower condition to see the other ones.";
/// The explanation for a point in time that ended.
const EXPIRED: &str = "The server does not keep the state of the list any more. Read the list \
                       again from its start.";
/// The explanation for a search that the server stopped.
const TIMED_OUT: &str = "The search reached the time limit of the server, so the list would be \
                         incomplete. Use a narrower condition.";
/// Orders the documents of a point in time. Every document has another value.
const SHARD_ORDER: &str = "_shard_doc";
/// Orders the documents of each shard.
const INDEX_ORDER: &str = "_doc";

/// Where a page starts, and the rules for its order.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Position {
    start: Start,
    /// The order without the last rule.
    sort: Vec<Data>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Start {
    /// After a document of a point in time. The first page has no values.
    Point { id: String, after: Vec<Data> },
    /// After a number of documents.
    Offset(usize),
}

impl Position {
    fn read(Mark(text): &Mark) -> Option<Self> {
        let mark = Data::parse(text).ok()?;
        let start = match json::text_at(&mark, &["pit"]) {
            Some(id) => Start::Point {
                id: id.to_owned(),
                after: json::list_at(&mark, &["after"]).to_vec(),
            },
            None => Start::Offset(mark.get("from")?.as_integer()?.try_into().ok()?),
        };
        Some(Self {
            start,
            sort: json::list_at(&mark, &["sort"]).to_vec(),
        })
    }

    fn write(self) -> Mark {
        let sort = ("sort", Data::Array(self.sort));
        let mark = match self.start {
            Start::Point { id, after } => {
                json::object([("pit", Data::Text(id)), ("after", Data::Array(after)), sort])
            }
            Start::Offset(skipped) => json::object([("from", number(skipped)), sort]),
        };
        Mark(mark.to_text())
    }

    /// Writes the search for a page. With a point in time, it reads one more document to
    /// find out if more follow.
    fn body(&self, query: Option<&Data>, page_size: usize, has_vectors: bool) -> Data {
        let mut body = Vec::new();
        let mut put = |name: &str, value| body.push((name.to_owned(), value));
        let last = match &self.start {
            Start::Point { id, after } => {
                put("size", number(page_size + 1));
                put("pit", request::point(id));
                put("track_total_hits", Data::Bool(false));
                if !after.is_empty() {
                    put("search_after", Data::Array(after.clone()));
                }
                SHARD_ORDER
            }
            Start::Offset(skipped) => {
                put("from", number(*skipped));
                put("size", number(page_size.min(MAX_WINDOW - skipped)));
                put("track_total_hits", number(MAX_WINDOW + 1));
                INDEX_ORDER
            }
        };
        let last = json::object([(last, Data::text("asc"))]);
        put(
            "sort",
            Data::Array([self.sort.as_slice(), &[last]].concat()),
        );
        put("seq_no_primary_term", Data::Bool(true));
        if has_vectors {
            put(
                "_source",
                json::object([("exclude_vectors", Data::Bool(false))]),
            );
        }
        if let Some(query) = query {
            put("query", query.clone());
        }
        Data::Object(body)
    }

    /// Returns the documents of an answer, and the start of the next page.
    fn split(&self, answer: &Data, page_size: usize) -> (Vec<Data>, Option<Self>) {
        let mut hits = json::list_at(answer, &["hits", "hits"]).to_vec();
        let start = match &self.start {
            Start::Point { id, .. } => {
                let has_more = hits.len() > page_size;
                hits.truncate(page_size);
                let last = hits.last().filter(|_| has_more);
                last.map(|hit| Start::Point {
                    // The server can move the state to another node.
                    id: json::text_at(answer, &["pit_id"]).unwrap_or(id).to_owned(),
                    after: json::list_at(hit, &["sort"]).to_vec(),
                })
            }
            Start::Offset(skipped) => {
                let end = skipped + hits.len();
                let total = json::at(answer, &["hits", "total", "value"]);
                let total = total.and_then(|total| usize::try_from(total.as_integer()?).ok());
                let has_more = !hits.is_empty() && total.is_some_and(|total| total > end);
                has_more.then_some(Start::Offset(end))
            }
        };
        let next = start.map(|start| Self {
            start,
            sort: self.sort.clone(),
        });
        (hits, next)
    }
}

fn number(value: usize) -> Data {
    Data::Number(value.to_string())
}

impl Work<'_> {
    /// Reads the first page. A server without a point in time, or a user without the
    /// privilege, gets a list with a limited length.
    async fn first_page(
        &self,
        place: &Place,
        query: Option<&Data>,
        order: &[(String, Direction)],
        page_size: usize,
    ) -> Result<(Vec<Data>, Option<Position>), Error> {
        let sort = match order {
            [] => Vec::new(),
            order => {
                let answer = self.read(&Read::mapping(place.name())).await?;
                let indexes = json::fields_at(&answer, &[]).iter();
                let mappings: Vec<&Data> = indexes
                    .filter_map(|(_, index)| index.get("mappings"))
                    .collect();
                mapping::sort(&mappings, order)?
            }
        };
        if self.release()?.has_points() {
            match self.open_point(place.name()).await {
                Ok(id) => {
                    let start = Start::Point {
                        id: id.clone(),
                        after: Vec::new(),
                    };
                    let position = Position {
                        start,
                        sort: sort.clone(),
                    };
                    match self.next_page(place, query, position, page_size).await {
                        Err(Error::Server(error)) => {
                            log::debug!("The search needs another form: {error}");
                            self.close_point(&id).await;
                        }
                        result => return result,
                    }
                }
                Err(Error::Server(error)) => log::debug!("No point in time is possible: {error}"),
                Err(error) => return Err(error),
            }
        }
        let start = Start::Offset(0);
        self.next_page(place, query, Position { start, sort }, page_size)
            .await
    }

    async fn next_page(
        &self,
        place: &Place,
        query: Option<&Data>,
        position: Position,
        page_size: usize,
    ) -> Result<(Vec<Data>, Option<Position>), Error> {
        let name = match &position.start {
            Start::Point { .. } => None,
            Start::Offset(skipped) if *skipped >= MAX_WINDOW => {
                return Err(Error::NotPossible(WINDOW_END.to_owned()));
            }
            Start::Offset(_) => Some(place.name()),
        };
        let has_vectors = self.release()?.can_ask_for_vectors();
        let body = position.body(query, page_size, has_vectors);
        let answer = self.read(&Read::search(name, &body)?).await;
        let answer = answer.map_err(|error| match failure::is_missing_point(&error) {
            true => Error::NotPossible(EXPIRED.to_owned()),
            false => error,
        })?;
        if json::is(answer.get("timed_out"), true) {
            return Err(Error::NotPossible(TIMED_OUT.to_owned()));
        }
        let (hits, next) = position.split(&answer, page_size);
        if let (Start::Point { id, .. }, None) = (&position.start, &next) {
            let id = json::text_at(&answer, &["pit_id"]).unwrap_or(id);
            self.close_point(id).await;
        }
        Ok((hits, next))
    }

    async fn open_point(&self, name: &str) -> Result<String, Error> {
        let release = self.release()?;
        let answer = self.read(&Read::open_point(name, release)).await?;
        let id = answer.get("id").or(answer.get("pit_id"));
        let id = id.and_then(Data::as_text);
        id.map(str::to_owned).ok_or_else(|| {
            Error::NotPossible("The server did not name the point in time.".to_owned())
        })
    }

    /// Releases the memory of the server. The server also does it by itself after some
    /// minutes, so a failure is no problem.
    async fn close_point(&self, id: &str) {
        let result = async {
            let request = Read::close_point(id, self.release()?)?;
            self.read(&request).await
        };
        if let Err(error) = result.await {
            log::debug!("The point in time stays open: {error}");
        }
    }
}

impl Documents for SearchStore {
    fn example(&self, _: &Place) -> String {
        "status:open AND total:>100".to_owned()
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        filter::query(filter).map(|_| ())
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let condition = filter::query(&query.filter).map_err(Error::Syntax)?;
        let condition = condition.as_ref();
        let position = after.map(|mark| {
            Position::read(mark).ok_or_else(|| {
                Error::NotPossible("The mark is not from this connection.".to_owned())
            })
        });
        let position = position.transpose()?;
        // A search reads one more document than the page contains.
        let page_size = query.page_size.clamp(1, MAX_WINDOW - 1);
        let start = Instant::now();
        let (hits, next) = self
            .api
            .run(control, Access::Read, async |work| match position {
                None => {
                    let page = work.first_page(place, condition, &query.sort, page_size);
                    page.await
                }
                Some(position) => work.next_page(place, condition, position, page_size).await,
            })?;
        let elapsed = start.elapsed();
        self.known.learn_documents(place, &hits);
        Ok(DocumentPage {
            elapsed,
            documents: hits
                .into_iter()
                .map(|mut hit| changes::document(place, &mut hit))
                .collect(),
            next: next.map(Position::write),
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let query = filter::query(filter).map_err(Error::Syntax)?;
        let query = query.map(|query| ("query".to_owned(), query));
        let body = Data::Object(query.into_iter().collect());
        let request = Read::count(place.name(), &body)?;
        let answer = self.api.run(control, Access::Read, async |work| {
            work.read(&request).await
        })?;
        let failed = json::at(&answer, &["_shards", "failed"]).and_then(Data::as_integer);
        if failed.is_some_and(|failed| failed > 0) {
            return Err(Error::NotPossible(
                "A part of the index did not answer, so the number is unknown.".to_owned(),
            ));
        }
        let count = answer.get("count").and_then(Data::as_integer);
        count
            .and_then(|count| count.try_into().ok())
            .ok_or_else(|| {
                Error::NotPossible("The server did not return the number of documents.".to_owned())
            })
    }

    fn settle(&self, content: Data, is_new: bool) -> Result<Data, Error> {
        changes::settle(content, is_new)
    }

    /// The server has only one version for the complete document.
    fn compares_document(&self, _: &Document, _: &Data) -> bool {
        true
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        Ok(ChangePlan {
            commands: write_changes(place, changes)?,
            is_atomic: false,
            notes: Vec::new(),
        })
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        self.perform(place, changes, permit, control)
    }
}

/// Takes the value of a field out of an object.
pub(super) fn take(object: &mut Data, name: &str) -> Option<Data> {
    let Data::Object(fields) = object else {
        return None;
    };
    let (_, value) = fields.iter_mut().find(|(field, _)| field == name)?;
    Some(mem::replace(value, Data::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(after: &[i64]) -> Position {
        Position {
            start: Start::Point {
                id: "46To\"".to_owned(),
                after: after.iter().map(|number| Data::integer(*number)).collect(),
            },
            sort: vec![Data::parse(r#"{"total": {"order": "asc"}}"#).unwrap()],
        }
    }

    fn answer(count: usize, rest: &str) -> Data {
        let hits: Vec<String> = (0..count)
            .map(|number| format!(r#"{{"_id": "{number}", "sort": [null, {number}]}}"#))
            .collect();
        Data::parse(&format!(
            r#"{{{rest} "hits": {{"total": {{"value": 25, "relation": "eq"}},
            "hits": [{}]}}}}"#,
            hits.join(", ")
        ))
        .unwrap()
    }

    #[test]
    fn a_mark_returns() {
        let offset = Position {
            start: Start::Offset(200),
            sort: Vec::new(),
        };
        for position in [point(&[9_223_372_036_854_775_807, 4]), offset] {
            assert_eq!(Position::read(&position.clone().write()), Some(position));
        }
        assert_eq!(Position::read(&Mark("200".to_owned())), None);
        assert_eq!(Position::read(&Mark("{\"from\": -1}".to_owned())), None);
    }

    #[test]
    fn a_point_in_time_continues_after_the_last_document() {
        let query = Data::parse(r#"{"term": {"a": 1}}"#).unwrap();
        assert_eq!(
            point(&[7, 8]).body(Some(&query), 10, true).to_text(),
            r#"{"size": 11, "pit": {"id": "46To\"", "keep_alive": "5m"}, "track_total_hits": false, "search_after": [7, 8], "sort": [{"total": {"order": "asc"}}, {"_shard_doc": "asc"}], "seq_no_primary_term": true, "_source": {"exclude_vectors": false}, "query": {"term": {"a": 1}}}"#
        );
        assert!(
            point(&[])
                .body(None, 10, false)
                .get("search_after")
                .is_none()
        );

        let (hits, next) = point(&[]).split(&answer(11, r#""pit_id": "new","#), 10);
        assert_eq!(hits.len(), 10);
        let expected = Start::Point {
            id: "new".to_owned(),
            after: vec![Data::Null, Data::integer(9)],
        };
        assert_eq!(next.unwrap().start, expected);
        let (hits, next) = point(&[]).split(&answer(10, ""), 10);
        assert_eq!((hits.len(), next), (10, None));
    }

    #[test]
    fn a_list_without_a_point_in_time_has_a_limit() {
        let at = |skipped| Position {
            start: Start::Offset(skipped),
            sort: Vec::new(),
        };
        let body = at(9_900).body(None, 200, false);
        assert_eq!(body.get("size"), Some(&Data::integer(100)));
        assert_eq!(body.get("from"), Some(&Data::integer(9_900)));
        assert_eq!(body.get("sort").unwrap().to_text(), r#"[{"_doc": "asc"}]"#);
        let (_, next) = at(10).split(&answer(10, ""), 10);
        assert_eq!(next.unwrap().start, Start::Offset(20));
        assert_eq!(at(20).split(&answer(5, ""), 10).1, None);
        assert_eq!(at(20).split(&answer(0, ""), 10).1, None);
    }
}
