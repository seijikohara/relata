//! Describes what a request can destroy.

use hyper::Method;

use super::super::{
    access::{decode, split, statement},
    json,
    request::Message,
};
use crate::Data;

/// The names that stand for everything.
const ALL: [&str; 2] = ["*", "_all"];
/// The paths of the templates, with their names for a message.
const TEMPLATES: [(&str, &str); 3] = [
    ("_component_template", "component template"),
    ("_index_template", "index template"),
    ("_template", "index template"),
];

/// Returns a sentence for the question before the request runs.
pub(super) fn danger(message: &Message) -> Option<String> {
    let (path, parameters) = split(&message.path);
    let path = path.trim_matches('/');
    let parts: Vec<_> = path.split('/').map(decode).collect();
    let parts: Vec<&str> = parts.iter().map(AsRef::as_ref).collect();
    let is_put = matches!(message.method, Method::PUT | Method::POST);
    if message.method == Method::DELETE {
        return deletion(&parts);
    }
    match (parts.as_slice(), parts.last().copied()) {
        ([name, _, ..], Some("_delete_by_query")) => Some(format!(
            "The request deletes the documents of {} that match its query.",
            subject(name)
        )),
        ([name, _, ..], Some("_update_by_query")) => {
            let has_query = has_query(message) || parameters.split('&').any(is_query);
            (!has_query).then(|| {
                let subject = subject(name);
                format!("The request has no query, so it changes all documents of {subject}.")
            })
        }
        ([name, _], Some("_close")) => Some(format!(
            "The request closes {}. Nobody can read or change the documents until the index is \
             open again.",
            subject(name)
        )),
        (["_cluster", "settings"], _) if is_put => {
            Some("The request changes the settings of the whole cluster.".to_owned())
        }
        (["_aliases"], _) if is_put => {
            let names = removed_indexes(message);
            (!names.is_empty()).then(|| index_deletion(&names.join(",")))
        }
        ([.., "_sql"], _) => {
            let statement = statement(message.body.as_deref()?)?;
            let first = statement.split_whitespace().next()?;
            first
                .eq_ignore_ascii_case("delete")
                .then(|| "The statement deletes documents.".to_owned())
        }
        _ => None,
    }
}

fn is_query(parameter: &str) -> bool {
    parameter
        .strip_prefix("q=")
        .is_some_and(|value| !value.is_empty())
}

fn has_query(message: &Message) -> bool {
    let body = message.body.as_deref();
    let body = body.and_then(|body| Data::parse(body).ok());
    let query = body.as_ref().and_then(|body| json::at(body, &["query"]));
    query.is_some_and(|query| *query != Data::Null)
}

fn deletion(parts: &[&str]) -> Option<String> {
    let text = match parts {
        ["_data_stream", name] => format!(
            "The request deletes {} with all documents.",
            objects(name, "data stream", "data streams")
        ),
        ["_snapshot", _, name] => format!(
            "The request deletes {}. Nobody can restore it afterwards.",
            objects(name, "snapshot", "snapshots")
        ),
        ["_snapshot", name] => format!(
            "The request removes {} from the cluster. The snapshots stay in the storage.",
            objects(name, "repository", "repositories")
        ),
        [kind, name] => {
            let (_, kind) = TEMPLATES.iter().find(|(path, _)| path == kind)?;
            let objects = objects(name, kind, &format!("{kind}s"));
            format!("The request deletes {objects}.")
        }
        [name] if ALL.contains(name) || !name.starts_with('_') => index_deletion(name),
        _ => return None,
    };
    Some(text)
}

fn index_deletion(name: &str) -> String {
    format!(
        "The request deletes {} with all documents.",
        objects(name, "index", "indexes")
    )
}

/// Returns the names of the indexes that a change of the aliases deletes.
fn removed_indexes(message: &Message) -> Vec<String> {
    let body = message.body.as_deref();
    let body = body.and_then(|body| Data::parse(body).ok());
    let body = body.unwrap_or(Data::Null);
    let actions = json::list_at(&body, &["actions"]).iter();
    let targets = actions.filter_map(|action| action.get("remove_index"));
    let names = targets.flat_map(|target| {
        let index = target.get("index").into_iter();
        index
            .chain(target.get("indices"))
            .flat_map(|names| match names {
                Data::Array(names) => names.as_slice(),
                name => std::slice::from_ref(name),
            })
    });
    names.filter_map(Data::as_text).map(str::to_owned).collect()
}

/// Describes the indexes in front of an operation.
fn subject(name: &str) -> String {
    objects(name, "index", "indexes")
}

/// Describes the objects that a name selects.
fn objects(name: &str, singular: &str, plural: &str) -> String {
    let mut names = name.split(',').map(str::trim);
    if names.clone().any(|name| ALL.contains(&name)) {
        format!("ALL {plural} of the cluster")
    } else if name.contains('*') {
        format!("all {plural} that match {name}")
    } else if names.nth(1).is_some() {
        format!("the {plural} {name}")
    } else {
        format!("the {singular} {name}")
    }
}

#[cfg(test)]
mod tests {
    use super::{super::parse::parse, *};

    fn text(request: &str) -> Option<String> {
        danger(&parse(request).unwrap().message)
    }

    #[test]
    fn a_loss_of_data_has_a_warning() {
        for (request, expected) in [
            (
                "DELETE /orders",
                "The request deletes the index orders with all documents.",
            ),
            (
                "DELETE orders/?timeout=1s",
                "The request deletes the index orders with all documents.",
            ),
            (
                "DELETE /a,b",
                "The request deletes the indexes a,b with all documents.",
            ),
            (
                "DELETE /logs-*",
                "The request deletes all indexes that match logs-* with all documents.",
            ),
            (
                "DELETE /*",
                "The request deletes ALL indexes of the cluster with all documents.",
            ),
            (
                "DELETE /%5Fall",
                "The request deletes ALL indexes of the cluster with all documents.",
            ),
            (
                "DELETE /*,-.kibana",
                "The request deletes ALL indexes of the cluster with all documents.",
            ),
            (
                "DELETE /_data_stream/logs",
                "The request deletes the data stream logs with all documents.",
            ),
            (
                "DELETE /_index_template/a",
                "The request deletes the index template a.",
            ),
            (
                "DELETE /_snapshot/backup/monday",
                "The request deletes the snapshot monday. Nobody can restore it afterwards.",
            ),
            (
                "DELETE /_snapshot/backup",
                "The request removes the repository backup from the cluster. The snapshots stay \
                 in the storage.",
            ),
            (
                "POST /orders/_delete_by_query\n{\"query\": {\"match_all\": {}}}",
                "The request deletes the documents of the index orders that match its query.",
            ),
            (
                "POST /orders/_update_by_query?conflicts=proceed",
                "The request has no query, so it changes all documents of the index orders.",
            ),
            (
                "POST /orders/_update_by_query\n{\"query\": null}",
                "The request has no query, so it changes all documents of the index orders.",
            ),
            (
                "POST /orders/_close",
                "The request closes the index orders. Nobody can read or change the documents \
                 until the index is open again.",
            ),
            (
                "PUT /_cluster/settings\n{}",
                "The request changes the settings of the whole cluster.",
            ),
            (
                "POST /_plugins/_sql\n{\"query\": \"delete from a\"}",
                "The statement deletes documents.",
            ),
            (
                "POST /_aliases\n{\"actions\": [{\"add\": {\"index\": \"b\", \"alias\": \"a\"}}, \
                 {\"remove_index\": {\"index\": \"a\"}}]}",
                "The request deletes the index a with all documents.",
            ),
            (
                "POST _aliases/\n{\"actions\": [{\"remove_index\": {\"indices\": [\"a\", \"b\"]}}, \
                 {\"remove_index\": {\"index\": \"c\"}}]}",
                "The request deletes the indexes a,b,c with all documents.",
            ),
            (
                "POST /_aliases\n{\"actions\": [{\"remove_index\": {\"index\": \"logs-*\"}}]}",
                "The request deletes all indexes that match logs-* with all documents.",
            ),
            (
                "POST /_aliases\n{\"actions\": [{\"remove_index\": {\"index\": \"*\"}}]}",
                "The request deletes ALL indexes of the cluster with all documents.",
            ),
            (
                "POST /_aliases\n{\"actions\": [{\"remove_index\": {\"indices\": [\"a\", \"_all\"]}}]}",
                "The request deletes ALL indexes of the cluster with all documents.",
            ),
        ] {
            assert_eq!(text(request).as_deref(), Some(expected), "{request}");
        }
    }

    #[test]
    fn other_requests_have_no_warning() {
        for request in [
            "GET /orders",
            "PUT /orders",
            "GET /_cluster/settings",
            "DELETE /orders/_doc/1",
            "DELETE /_search/scroll",
            "DELETE /orders/_alias/shop",
            "POST /orders/_update_by_query?q=a:1",
            "POST /orders/_update_by_query\n{\"query\": {\"term\": {\"a\": 1}}}",
            "POST /_sql\n{\"query\": \"SELECT 1\"}",
            "POST /orders/_open",
            "POST /_aliases\n{\"actions\": [{\"remove\": {\"index\": \"a\", \"alias\": \"b\"}}]}",
            "POST /_aliases\n{}",
        ] {
            assert_eq!(text(request), None, "{request}");
        }
    }
}
