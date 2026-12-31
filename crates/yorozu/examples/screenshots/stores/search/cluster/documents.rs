//! Searches and changes the documents.

use yorozu_core::Data;

use super::{
    super::{
        answers::{Answer, TOOK, json, number, object, shards},
        query::{Hit, accepts, check, sort},
    },
    Address, Cluster, Stored,
};

/// The number of documents of a search without a size.
const DEFAULT_SIZE: usize = 10;

fn size(content: &Data, name: &str) -> Option<usize> {
    content.get(name)?.as_integer()?.try_into().ok()
}

/// Returns the documents that meet the condition of a request.
fn find_all(hits: Vec<Hit>, content: &Data, body: &str) -> Result<Vec<Hit>, Answer> {
    let Some(query) = content.get("query") else {
        return Ok(hits);
    };
    check(query, body)?;
    let mut found = Vec::new();
    for hit in hits {
        if accepts(query, &hit)? {
            found.push(hit);
        }
    }
    Ok(found)
}

/// Describes a change of a document.
fn changed(status: u16, index: &str, id: &str, result: &str, change: usize) -> Answer {
    let body = object([
        ("_index", Data::text(index)),
        ("_id", Data::text(id)),
        ("result", Data::text(result)),
        ("_shards", shards()),
        ("_seq_no", number(change)),
        ("_primary_term", Data::integer(1)),
    ]);
    Answer { status, body }
}

fn conflict(id: &str, reason: &str) -> Answer {
    let reason = format!("[{id}]: version conflict, {reason}");
    Answer::error(409, "version_conflict_engine_exception", &reason, &[])
}

impl Cluster {
    pub(super) fn search(
        &self,
        name: Option<&str>,
        content: &Data,
        body: &str,
    ) -> Result<Answer, Answer> {
        let point = content.get("pit").and_then(|point| point.get("id"));
        let hits = match (point.and_then(Data::as_text), name) {
            (Some(id), _) => self.points.get(id).cloned().ok_or_else(|| {
                let reason = format!("No search context found for id [{id}]");
                Answer::error(404, "search_context_missing_exception", &reason, &[])
            })?,
            (None, Some(name)) => self.hits(name)?,
            (None, None) => {
                let names = self.indexes.keys().filter(|name| !name.starts_with('.'));
                let hits = names.map(|name| self.hits(name));
                hits.collect::<Result<Vec<_>, _>>()?.concat()
            }
        };
        let hits = find_all(hits, content, body)?;
        let total = hits.len();
        let rules = match content.get("sort") {
            Some(Data::Array(rules)) => rules.as_slice(),
            _ => &[],
        };
        let hits = sort(hits, rules);
        let start = match content.get("search_after") {
            // The last value names one document.
            Some(Data::Array(after)) => {
                let mut hits = hits.iter();
                let position = hits.position(|(_, values)| values.last() == after.last());
                position.map_or(total, |position| position + 1)
            }
            _ => size(content, "from").unwrap_or_default(),
        };
        let count = size(content, "size").unwrap_or(DEFAULT_SIZE);
        let hits = hits.into_iter().skip(start).take(count);
        let hits = hits.map(|(hit, values)| {
            let mut hit = hit.to_data();
            if let Data::Object(fields) = &mut hit
                && !rules.is_empty()
            {
                fields.push(("sort".to_owned(), Data::Array(values)));
            }
            hit
        });
        let hits = Data::Array(hits.collect());
        let hits = if content.get("track_total_hits") == Some(&Data::Bool(false)) {
            object([("hits", hits)])
        } else {
            let total = object([("value", number(total)), ("relation", Data::text("eq"))]);
            object([("total", total), ("hits", hits)])
        };
        let mut answer = vec![
            ("took".to_owned(), Data::integer(TOOK)),
            ("timed_out".to_owned(), Data::Bool(false)),
            ("_shards".to_owned(), shards()),
            ("hits".to_owned(), hits),
        ];
        answer.extend(point.map(|id| ("pit_id".to_owned(), id.clone())));
        Ok(Answer::ok(Data::Object(answer)))
    }

    pub(super) fn count(&self, name: &str, content: &Data, body: &str) -> Result<Answer, Answer> {
        let count = find_all(self.hits(name)?, content, body)?.len();
        Ok(Answer::ok(object([
            ("count", number(count)),
            ("_shards", shards()),
        ])))
    }

    /// Describes the condition of a search. The text for all documents is `*:*`.
    pub(super) fn validate(&self, name: &str, content: &Data) -> Result<Answer, Answer> {
        let query = content.get("query");
        let text = query.and_then(|query| query.get("query_string")?.get("query")?.as_text());
        let explanations = self.resolve(name)?.into_iter().map(|index| {
            object([
                ("index", Data::Text(index)),
                ("valid", Data::Bool(true)),
                ("explanation", Data::text(text.unwrap_or("*:*"))),
            ])
        });
        Ok(Answer::ok(object([
            ("_shards", shards()),
            ("valid", Data::Bool(true)),
            ("explanations", Data::Array(explanations.collect())),
        ])))
    }

    pub(super) fn find(&self, name: &str, id: &str, address: &Address) -> Result<Answer, Answer> {
        let routing = address.parameter("routing");
        let mut hits = self.hits(name)?.into_iter();
        let hit = hits.find(|hit| hit.id == id && hit.routing.as_deref() == routing);
        let Some(mut hit) = hit.map(|hit| hit.to_data()) else {
            let body = object([
                ("_index", Data::text(name)),
                ("_id", Data::text(id)),
                ("found", Data::Bool(false)),
            ]);
            return Ok(Answer { status: 404, body });
        };
        if let Data::Object(fields) = &mut hit {
            fields.push(("found".to_owned(), Data::Bool(true)));
        }
        Ok(Answer::ok(hit))
    }

    /// Refuses a text for a field with a number.
    fn check_types(&self, index: &str, id: &str, content: &Data) -> Result<(), Answer> {
        let mappings = &self.indexes[index].mappings;
        for (name, value) in content.fields().into_iter().flatten() {
            let field = mappings.get("properties").and_then(|all| all.get(name));
            let kind = field.and_then(|field| field.get("type")?.as_text());
            let is_number = kind.is_some_and(|kind| ["double", "integer"].contains(&kind));
            if let (true, Data::Text(text)) = (is_number, value)
                && text.parse::<f64>().is_err()
            {
                let kind = kind.unwrap_or_default();
                let reason = format!(
                    "failed to parse field [{name}] of type [{kind}] in document with id '{id}'. \
                     Preview of field's value: '{text}'"
                );
                let kind = "mapper_parsing_exception";
                return Err(Answer::error(400, kind, &reason, &[]));
            }
        }
        Ok(())
    }

    /// Stores a content, and returns the number of the change.
    fn store(&mut self, index: &str, id: &str, content: Data, address: &Address) -> usize {
        let Some(index) = self.indexes.get_mut(index) else {
            return 0;
        };
        let number = index.next;
        index.next += 1;
        let document = Stored {
            id: id.to_owned(),
            routing: address.parameter("routing").map(str::to_owned),
            number,
            content,
        };
        let mut documents = index.documents.iter_mut();
        match documents.find(|stored| stored.is_at(id, address)) {
            Some(stored) => *stored = document,
            None => index.documents.push(document),
        }
        number
    }

    /// Compares the number of the last change with the condition of a request.
    fn check_number(&self, index: &str, id: &str, address: &Address) -> Result<(), Answer> {
        let Some(expected) = address.parameter("if_seq_no") else {
            return Ok(());
        };
        let mut documents = self.indexes[index].documents.iter();
        let current = documents.find(|document| document.is_at(id, address));
        let current = match current {
            Some(document) if document.number.to_string() == expected => return Ok(()),
            Some(document) => format!(
                "current document has seqNo [{}] and primary term [1]",
                document.number
            ),
            None => "but no document was found".to_owned(),
        };
        let reason = format!("required seqNo [{expected}], primary term [1]. {current}");
        Err(conflict(id, &reason))
    }

    pub(super) fn create(
        &mut self,
        name: &str,
        id: &str,
        content: Data,
        address: &Address,
    ) -> Result<Answer, Answer> {
        let index = self.write_index(name)?;
        let mut documents = self.indexes[&index].documents.iter();
        if documents.any(|document| document.is_at(id, address)) {
            let reason = "document already exists (current version [1])";
            return Err(conflict(id, reason));
        }
        self.check_types(&index, id, &content)?;
        let number = self.store(&index, id, content, address);
        Ok(changed(201, &index, id, "created", number))
    }

    pub(super) fn replace(
        &mut self,
        name: &str,
        id: &str,
        content: Data,
        address: &Address,
    ) -> Result<Answer, Answer> {
        let index = self.write_index(name)?;
        self.check_number(&index, id, address)?;
        self.check_types(&index, id, &content)?;
        let mut documents = self.indexes[&index].documents.iter();
        let is_known = documents.any(|document| document.is_at(id, address));
        let number = self.store(&index, id, content, address);
        Ok(match is_known {
            true => changed(200, &index, id, "updated", number),
            false => changed(201, &index, id, "created", number),
        })
    }

    pub(super) fn delete(
        &mut self,
        name: &str,
        id: &str,
        address: &Address,
    ) -> Result<Answer, Answer> {
        let name = self.write_index(name)?;
        self.check_number(&name, id, address)?;
        let Some(index) = self.indexes.get_mut(&name) else {
            return Err(Answer::missing_index(&name));
        };
        let number = index.next;
        index.next += 1;
        index
            .documents
            .retain(|document| !document.is_at(id, address));
        Ok(changed(200, &name, id, "deleted", number))
    }

    pub(super) fn delete_found(
        &mut self,
        name: &str,
        content: &Data,
        body: &str,
    ) -> Result<Answer, Answer> {
        let found = find_all(self.hits(name)?, content, body)?;
        for hit in &found {
            if let Some(index) = self.indexes.get_mut(&hit.index) {
                index.next += 1;
                index
                    .documents
                    .retain(|document| document.id != hit.id || document.routing != hit.routing);
            }
        }
        let count = number(found.len());
        Ok(Answer::ok(object([
            ("took", Data::integer(TOOK)),
            ("timed_out", Data::Bool(false)),
            ("total", count.clone()),
            ("deleted", count),
            ("batches", Data::integer(1)),
            ("version_conflicts", Data::integer(0)),
            ("noops", Data::integer(0)),
            ("failures", json("[]")),
        ])))
    }
}
