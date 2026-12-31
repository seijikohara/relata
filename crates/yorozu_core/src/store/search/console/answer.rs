//! Translates the answers of the server.

use std::collections::HashMap;

use hyper::{Method, StatusCode, header};

use super::super::{
    Place, PlaceKind,
    access::{decode, split},
    changes, failure, json,
    request::Message,
    work,
};
use crate::{Access, Data, Error, Reply};

/// The parts of the answer to a search that have a message of their own, or that describe
/// only the work of the server.
const KNOWN_PARTS: [&str; 5] = ["_shards", "hits", "num_reduce_phases", "timed_out", "took"];
/// The parts of a hit that the user asked for, and that do not belong to the document.
const HIT_PARTS: [&str; 5] = [
    "_explanation",
    "fields",
    "highlight",
    "inner_hits",
    "matched_queries",
];
const EMPTY_TABLE: &str = "The list has no rows.";
const MORE_ROWS: &str = "The server has more rows. Set fetch_size in the body to read more rows at \
                         once.";
const PARTIAL: &str = "A part of the data did not answer in time, so the result is incomplete.";
/// The state of a PPL query that did not end in time.
const RUNNING: &str = "RUNNING";
const TIMED_OUT: &str = "The search reached its time limit, so the result is incomplete.";

/// Translates an answer. The caller reads at most `limit` documents or rows.
pub(super) fn replies(
    message: &Message,
    access: Access,
    answer: &work::Answer,
    limit: usize,
) -> Result<Vec<Reply>, Error> {
    let status = answer.status;
    let fail = || Err(failure::explain(status, &answer.body, access));
    let is_failure = matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
        || status.is_server_error();
    if is_failure {
        return fail();
    }
    let status_text = Reply::Message(format!("The server answered with the status {status}."));
    if message.method == Method::HEAD {
        return Ok(vec![status_text]);
    }
    let content = content(answer);
    if !status.is_success() {
        // The server also describes a missing document with such a status.
        return match content {
            Some(data @ Data::Object(_)) if !failure::has_error(&data) => {
                Ok(vec![Reply::Value(data), status_text])
            }
            _ => fail(),
        };
    }
    if answer.body.is_empty() {
        return Ok(vec![status_text]);
    }
    let Some(data) = content else {
        // The user can ask for another form, such as `format=txt`.
        let text = std::str::from_utf8(&answer.body).map_err(|_| {
            let text = "The answer of the server is neither JSON nor a text.".to_owned();
            match access {
                Access::Read => Error::NotPossible(text),
                Access::Write => Error::Incomplete(text),
            }
        })?;
        return Ok(vec![Reply::Value(Data::text(text))]);
    };
    if let Some(error) = canceled(&data) {
        return Err(error);
    }
    let (path, _) = split(&message.path);
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let replies = match parts.as_slice() {
        ["_cat", ..] => objects(&data, limit),
        [.., "_bulk"] => bulk(&data),
        _ if parts.contains(&"_search") => search(&data, &parts, limit),
        _ if ["_sql", "_ppl", "_query"]
            .iter()
            .any(|name| parts.contains(name)) =>
        {
            table(&data, is_columnar(message), limit)
        }
        _ => None,
    };
    Ok(replies.unwrap_or_else(|| vec![Reply::Value(data)]))
}

/// Returns the JSON of an answer, or `None` for another form.
fn content(answer: &work::Answer) -> Option<Data> {
    let kind = answer.headers.get(header::CONTENT_TYPE);
    let is_json = kind.is_none_or(|kind| {
        let kind = kind.to_str().unwrap_or_default();
        kind.contains("json")
    });
    is_json.then(|| json::read(&answer.body).ok()).flatten()
}

/// Returns the error for a request such as `_update_by_query` that ended early. The server
/// answers it as a success.
fn canceled(data: &Data) -> Option<Error> {
    data.get("canceled")?.as_text()?;
    let count = |name| data.get(name).and_then(Data::as_integer).unwrap_or(0);
    let changed = count("updated") + count("created") + count("deleted");
    Some(match changed {
        0 => Error::Canceled,
        _ => Error::Incomplete(format!(
            "The server stopped the request after {} of {} documents.",
            grouped(changed),
            grouped(count("total"))
        )),
    })
}

/// Writes a number with a comma after each group of three digits.
fn grouped(number: i64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn counted(number: i64, singular: &str, plural: &str) -> String {
    let noun = if number == 1 { singular } else { plural };
    format!("{} {noun}", grouped(number))
}

/// Creates the replies for a table.
fn rows(columns: Vec<String>, mut rows: Vec<Vec<Data>>, limit: usize) -> Vec<Reply> {
    let is_truncated = rows.len() > limit;
    rows.truncate(limit);
    let table = Reply::Rows {
        columns: columns.into(),
        rows,
    };
    let end = is_truncated.then_some(Reply::Truncated);
    [table].into_iter().chain(end).collect()
}

/// Reads a list of objects as a table.
fn objects(data: &Data, limit: usize) -> Option<Vec<Reply>> {
    let Data::Array(list) = data else {
        return None;
    };
    if list.is_empty() {
        return Some(vec![Reply::Message(EMPTY_TABLE.to_owned())]);
    }
    let mut columns: Vec<String> = Vec::new();
    let mut positions: HashMap<&str, usize> = HashMap::new();
    for object in list {
        for (name, _) in object.fields()? {
            positions.entry(name).or_insert_with(|| {
                columns.push(name.clone());
                columns.len() - 1
            });
        }
    }
    let list = list.iter().take(limit.saturating_add(1)).map(|object| {
        let mut row = vec![Data::Null; columns.len()];
        for (name, value) in json::fields_at(object, &[]) {
            if let Some(position) = positions.get(name.as_str()) {
                row[*position] = value.clone();
            }
        }
        row
    });
    let list = list.collect();
    Some(rows(columns, list, limit))
}

fn is_columnar(message: &Message) -> bool {
    let body = message.body.as_deref();
    let body = body.and_then(|body| Data::parse(body).ok());
    body.is_some_and(|body| json::is(body.get("columnar"), true))
}

/// Reads the result of SQL, PPL, or ES|QL. The answer of a statement that still runs has no
/// rows yet, and its other fields tell how to get them.
fn table(data: &Data, is_columnar: bool, limit: usize) -> Option<Vec<Reply>> {
    if json::text_at(data, &["status"]) == Some(RUNNING) || json::is(data.get("is_running"), true) {
        return None;
    }
    let (columns, values) = match data.get("schema") {
        // OpenSearch.
        Some(Data::Array(columns)) => (columns, data.get("datarows")?),
        _ => match data.get("columns")? {
            Data::Array(columns) => (columns, data.get("rows").or(data.get("values"))?),
            _ => return None,
        },
    };
    let names = columns.iter().map(|column| {
        let alias = json::text_at(column, &["alias"]);
        alias
            .or(json::text_at(column, &["name"]))
            .map(str::to_owned)
    });
    let names = names.collect::<Option<Vec<String>>>()?;
    let Data::Array(values) = values else {
        return None;
    };
    let lists = values.iter().map(|value| match value {
        Data::Array(parts) => Some(parts.as_slice()),
        _ => None,
    });
    let lists = lists.collect::<Option<Vec<&[Data]>>>()?;
    let values: Vec<Vec<Data>> = if is_columnar {
        let count = lists.first().map_or(0, |list| list.len());
        if lists.iter().any(|list| list.len() != count) {
            return None;
        }
        let row = |index: usize| lists.iter().map(|list| list[index].clone()).collect();
        (0..count).map(row).collect()
    } else {
        lists.into_iter().map(<[Data]>::to_vec).collect()
    };
    if values.iter().any(|row| row.len() != names.len()) {
        return None;
    }
    let mut replies = rows(names, values, limit);
    if json::text_at(data, &["cursor"]).is_some_and(|cursor| !cursor.is_empty()) {
        replies.push(Reply::Message(MORE_ROWS.to_owned()));
    }
    if json::is(data.get("is_partial"), true) {
        replies.push(Reply::Message(PARTIAL.to_owned()));
    }
    Some(replies)
}

/// Reads the documents, the other parts, and the messages of a search.
fn search(data: &Data, parts: &[&str], limit: usize) -> Option<Vec<Reply>> {
    let Data::Array(hits) = json::at(data, &["hits", "hits"])? else {
        return None;
    };
    let took = data.get("took").and_then(Data::as_integer)?;
    let mut replies = Vec::new();
    let others = json::fields_at(data, &[]).iter();
    let others: Vec<_> = others
        .filter(|(name, _)| !KNOWN_PARTS.contains(&name.as_str()))
        .collect();
    let has_result = ["aggregations", "suggest"]
        .iter()
        .any(|part| data.get(part).is_some());
    // The empty list shows that the search ran.
    if !hits.is_empty() || !has_result {
        let place = place(hits, parts);
        let documents = hits.iter().take(limit).map(|hit| document(&place, hit));
        replies.push(Reply::Documents(documents.collect()));
        if hits.len() > limit {
            replies.push(Reply::Truncated);
        }
    }
    for (name, value) in others {
        replies.push(Reply::Value(json::object([(name, value.clone())])));
    }
    let time = format!("The search took {} ms.", grouped(took));
    replies.push(Reply::Message(match total(data) {
        Some(total) => format!("{total} {time}"),
        None => time,
    }));
    if let Some(text) = missing_shards(data) {
        replies.push(Reply::Message(text));
    }
    if json::is(data.get("timed_out"), true) {
        replies.push(Reply::Message(TIMED_OUT.to_owned()));
    }
    Some(replies)
}

/// Returns the place whose documents have the same form as in the list of the app. The path
/// can name an alias, so the name of the index stays unless all hits belong to the path.
fn place(hits: &[Data], parts: &[&str]) -> Place {
    let name = decode(parts.first().copied().unwrap_or_default());
    let is_index = hits
        .iter()
        .all(|hit| json::text_at(hit, &["_index"]) == Some(name.as_ref()));
    let kind = match is_index {
        true => PlaceKind::Index,
        false => PlaceKind::Alias,
    };
    Place::new(kind, [name.as_ref()])
}

fn document(place: &Place, hit: &Data) -> Data {
    let mut document = changes::document(place, &mut hit.clone()).value;
    if let Data::Object(fields) = &mut document {
        let parts = json::fields_at(hit, &[]).iter();
        let parts = parts.filter(|(name, _)| HIT_PARTS.contains(&name.as_str()));
        fields.extend(parts.cloned());
    }
    document
}

/// Describes the number of the documents. A search can stop to count them.
fn total(data: &Data) -> Option<String> {
    let total = json::at(data, &["hits", "total"])?;
    // The parameter `rest_total_hits_as_int` selects the short form.
    let count = total.get("value").unwrap_or(total).as_integer();
    let count = count.filter(|count| *count >= 0)?;
    let verb = if count == 1 { "matches" } else { "match" };
    let start = match json::text_at(total, &["relation"]) {
        Some("gte") => "At least ",
        _ => "",
    };
    Some(format!(
        "{start}{} {verb}.",
        counted(count, "document", "documents")
    ))
}

fn missing_shards(data: &Data) -> Option<String> {
    let count = |name| json::at(data, &["_shards", name]).and_then(Data::as_integer);
    let failed = count("failed").filter(|failed| *failed > 0)?;
    let failures = json::list_at(data, &["_shards", "failures"]);
    let reason = failures
        .first()
        .and_then(|failure| json::text_at(failure, &["reason", "reason"]));
    let reason = reason.map_or_else(String::new, |reason| format!(" The first reason: {reason}"));
    Some(format!(
        "{} of {} failed, so the result is incomplete.{reason}",
        grouped(failed),
        counted(count("total").unwrap_or(failed), "shard", "shards")
    ))
}

/// Counts the operations of `_bulk`.
fn bulk(data: &Data) -> Option<Vec<Reply>> {
    let Data::Array(items) = data.get("items")? else {
        return None;
    };
    // Each item is an object with the name of the operation.
    let results = items.iter().filter_map(|item| item.fields()?.first());
    let failures: Vec<&Data> = results
        .filter_map(|(_, result)| result.get("error"))
        .collect();
    let succeeded = i64::try_from(items.len() - failures.len()).ok()?;
    let mut text = format!(
        "{} succeeded.",
        counted(succeeded, "operation", "operations")
    );
    if let Some(first) = failures.first() {
        let failed = i64::try_from(failures.len()).ok()?;
        let reason = json::text_at(first, &["reason"]).unwrap_or("The server gave no explanation.");
        let kind = json::text_at(first, &["type"]).unwrap_or_default();
        text.push_str(&format!(
            " {} failed. The first reason: {reason} ({kind})",
            counted(failed, "operation", "operations")
        ));
    }
    Some(vec![Reply::Message(text)])
}

#[cfg(test)]
mod tests;
