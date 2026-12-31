//! Decides whether a command changes something, and what it can destroy.
//!
//! MongoDB has no mode for a session that rejects changes. The functions examine the exact
//! document that the server receives, so a protected connection cannot send a change.

use mongodb::bson::{Bson, Document};

/// The commands that only read. All other commands are changes.
const READS: [&str; 38] = [
    "balancerStatus",
    "buildInfo",
    "buildinfo",
    "collStats",
    "connPoolStats",
    "connectionStatus",
    "count",
    "currentOp",
    "dataSize",
    "dbStats",
    "distinct",
    "find",
    "getClusterParameter",
    "getCmdLineOpts",
    "getDefaultRWConcern",
    "getLog",
    "getParameter",
    "getShardMap",
    "hello",
    "hostInfo",
    "isMaster",
    "isdbgrid",
    "ismaster",
    "listCollections",
    "listCommands",
    "listDatabases",
    "listIndexes",
    "listShards",
    "lockInfo",
    "ping",
    "replSetGetConfig",
    "replSetGetStatus",
    "rolesInfo",
    "serverStatus",
    "shardConnPoolStats",
    "top",
    "usersInfo",
    "whatsmyuri",
];

/// The stages of an aggregation that only read. All other stages are changes.
pub(super) const READING_STAGES: [&str; 47] = [
    "$addFields",
    "$bucket",
    "$bucketAuto",
    "$changeStream",
    "$changeStreamSplitLargeEvent",
    "$collStats",
    "$count",
    "$currentOp",
    "$densify",
    "$documents",
    "$facet",
    "$fill",
    "$geoNear",
    "$graphLookup",
    "$group",
    "$indexStats",
    "$limit",
    "$listClusterCatalog",
    "$listLocalSessions",
    "$listSampledQueries",
    "$listSearchIndexes",
    "$listSessions",
    "$lookup",
    "$match",
    "$planCacheStats",
    "$project",
    "$querySettings",
    "$queryStats",
    "$rankFusion",
    "$redact",
    "$replaceRoot",
    "$replaceWith",
    "$sample",
    "$score",
    "$scoreFusion",
    "$search",
    "$searchMeta",
    "$set",
    "$setWindowFields",
    "$shardedDataDistribution",
    "$skip",
    "$sort",
    "$sortByCount",
    "$unionWith",
    "$unset",
    "$unwind",
    "$vectorSearch",
];

/// The stages that store the result.
pub(super) const WRITING_STAGES: [&str; 2] = ["$out", "$merge"];

/// The value of the option `verbosity` that does not run the explained command.
pub(super) const PLAN_ONLY: &str = "queryPlanner";

/// Returns whether a command is certain to change nothing. The first field of a command
/// is its name.
pub(super) fn reads_only(command: &Document) -> bool {
    let Some((name, value)) = command.iter().next() else {
        return false;
    };
    match name.as_str() {
        "aggregate" => command.get_array("pipeline").is_ok_and(|stages| {
            let mut stages = stages.iter();
            stages.all(|stage| reads_only_stage(stage) && !stores_result(stage))
        }),
        "explain" => {
            let is_plan = command
                .get_str("verbosity")
                .is_ok_and(|text| text == PLAN_ONLY);
            is_plan || value.as_document().is_some_and(reads_only)
        }
        name => READS.contains(&name),
    }
}

fn reads_only_stage(stage: &Bson) -> bool {
    let Some(stage) = stage.as_document() else {
        return false;
    };
    let mut names = stage.keys();
    let name = names.next().map(String::as_str).unwrap_or_default();
    READING_STAGES.contains(&name) && names.next().is_none()
}

/// Searches a stage and all its inner stages for a stage that stores the result.
fn stores_result(value: &Bson) -> bool {
    match value {
        Bson::Document(fields) => fields
            .iter()
            .any(|(name, value)| WRITING_STAGES.contains(&name.as_str()) || stores_result(value)),
        Bson::Array(parts) => parts.iter().any(stores_result),
        _ => false,
    }
}

/// The commands that change everything or nothing, whatever their options are.
const INDIVISIBLE: [&str; 6] = [
    "collMod",
    "create",
    "createIndexes",
    "drop",
    "findAndModify",
    "renameCollection",
];

/// Returns whether a change is complete or has no effect if the server ends it early. All
/// other changes can leave a part of their work.
pub(super) fn is_indivisible(command: &Document) -> bool {
    let Some(name) = command.keys().next() else {
        return false;
    };
    // The only part of a command, or `None` if it has more parts.
    let only = |list: &str| match command.get_array(list).map(Vec::as_slice) {
        Ok([part]) => part.as_document(),
        _ => None,
    };
    match name.as_str() {
        "insert" => only("documents").is_some(),
        "update" => only("updates")
            .is_some_and(|change| matches!(change.get("multi"), None | Some(Bson::Boolean(false)))),
        "delete" => {
            only("deletes").is_some_and(|change| change.get("limit").and_then(as_number) == Some(1))
        }
        // The server writes the result into a temporary collection, and renames it.
        "aggregate" => last_stage(command).is_some_and(|stage| stage.contains_key("$out")),
        name => INDIVISIBLE.contains(&name),
    }
}

/// Returns whether a command is an aggregation that stores its result. The answer contains
/// no documents then.
pub(super) fn is_stored(command: &Document) -> bool {
    let is_aggregation = command
        .keys()
        .next()
        .is_some_and(|name| name == "aggregate");
    let names = |stage: &Document| WRITING_STAGES.iter().any(|name| stage.contains_key(name));
    is_aggregation && last_stage(command).is_some_and(names)
}

fn last_stage(command: &Document) -> Option<&Document> {
    command.get_array("pipeline").ok()?.last()?.as_document()
}

/// Describes what a command can destroy, as a sentence for the user. `database` is the
/// database that the command names. Without a name, the command uses the selected database.
pub(super) fn danger(command: &Document, database: Option<&str>) -> Option<String> {
    let (name, target) = command.iter().next()?;
    let in_database = |database: Option<&str>, collection: &str| match database {
        Some(database) => format!("{database}.{collection}"),
        None => collection.to_owned(),
    };
    let target = in_database(database, target.as_str().unwrap_or_default());
    match name.as_str() {
        "delete" => is_unlimited(command, "deletes", |change| {
            change.get("limit").and_then(as_number) != Some(1)
        })
        .then(|| format!("The command removes all documents of {target}.")),
        "update" => is_unlimited(command, "updates", |change| {
            change.get_bool("multi").unwrap_or_default()
        })
        .then(|| format!("The command changes all documents of {target}.")),
        "drop" => Some(format!(
            "The command removes {target} with all its documents and indexes."
        )),
        "dropDatabase" => {
            let database = match database {
                Some(database) => format!("the database {database}"),
                None => "the selected database".to_owned(),
            };
            Some(format!(
                "The command removes {database} with all its collections."
            ))
        }
        "dropIndexes" | "deleteIndexes" => Some(match command.get("index") {
            Some(Bson::String(index)) if index != "*" => {
                format!("The command removes the index {index} of {target}.")
            }
            Some(Bson::Document(_)) => format!("The command removes an index of {target}."),
            _ => format!("The command removes more than one index of {target}."),
        }),
        "renameCollection" if command.get_bool("dropTarget").unwrap_or_default() => {
            let to = command.get_str("to").unwrap_or_default();
            Some(format!("The command removes the existing collection {to}."))
        }
        "aggregate" => {
            let target = match last_stage(command)?.get("$out")? {
                Bson::String(target) => in_database(database, target),
                target => {
                    let target = target.as_document()?;
                    let other = target.get_str("db").ok();
                    in_database(other.or(database), target.get_str("coll").ok()?)
                }
            };
            Some(format!("The command replaces all documents of {target}."))
        }
        "shutdown" => Some("The command stops the server for all users.".to_owned()),
        "killOp" => Some("The command ends an operation that can belong to another user.".into()),
        _ => None,
    }
}

/// Returns whether a part of a command applies to all documents of a collection.
fn is_unlimited(command: &Document, list: &str, has_all: impl Fn(&Document) -> bool) -> bool {
    let changes = command.get_array(list).map(Vec::as_slice);
    let mut changes = changes.unwrap_or_default().iter();
    changes.any(|change| {
        change.as_document().is_some_and(|change| {
            change.get_document("q").is_ok_and(Document::is_empty) && has_all(change)
        })
    })
}

fn as_number(value: &Bson) -> Option<i64> {
    match value {
        Bson::Int32(number) => Some(i64::from(*number)),
        Bson::Int64(number) => Some(*number),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::doc;

    use super::*;

    #[test]
    fn only_known_commands_read() {
        for command in [
            doc! { "find": "orders", "filter": { "$where": "1" } },
            doc! { "aggregate": "orders", "pipeline": [] },
            doc! { "aggregate": "orders", "pipeline": [{ "$match": {} }, { "$count": "n" }] },
            doc! { "aggregate": 1, "pipeline": [{ "$currentOp": {} }] },
            doc! { "serverStatus": 1 },
            doc! { "explain": { "find": "orders" }, "verbosity": "executionStats" },
            doc! { "explain": { "delete": "orders" }, "verbosity": "queryPlanner" },
        ] {
            assert!(reads_only(&command), "{command}");
        }
        for command in [
            doc! {},
            doc! { "insert": "orders", "find": "orders" },
            doc! { "Find": "orders" },
            doc! { "mapReduce": "orders" },
            doc! { "unknown": 1 },
            doc! { "aggregate": "orders" },
            doc! { "aggregate": "orders", "pipeline": "x" },
            doc! { "aggregate": "orders", "pipeline": [{ "$unknown": 1 }] },
            doc! { "aggregate": "orders", "pipeline": [{ "$match": {}, "$out": "x" }] },
            doc! { "aggregate": "orders", "pipeline": [{ "$out": "x" }] },
            doc! { "aggregate": "orders", "pipeline": [{ "$merge": { "into": "x" } }] },
            doc! { "explain": { "delete": "orders" } },
            doc! { "explain": { "aggregate": "orders", "pipeline": [{ "$out": "x" }] } },
        ] {
            assert!(!reads_only(&command), "{command}");
        }
    }

    #[test]
    fn an_inner_stage_cannot_store_a_result() {
        let out = doc! { "$out": "copy" };
        let merge = doc! { "$merge": "copy" };
        for stage in [
            doc! { "$facet": { "a": [{ "$match": {} }], "b": [out.clone()] } },
            doc! { "$lookup": { "from": "users", "pipeline": [merge.clone()], "as": "u" } },
            doc! { "$unionWith": { "coll": "users", "pipeline": [out.clone()] } },
            doc! { "$unionWith": { "coll": "a", "pipeline": [
                { "$lookup": { "from": "b", "pipeline": [{ "$facet": { "x": [merge] } }] } },
            ] } },
        ] {
            let command = doc! { "aggregate": "orders", "pipeline": [stage] };
            assert!(!reads_only(&command), "{command}");
        }
    }

    #[test]
    fn a_dangerous_command_has_an_explanation() {
        let all = doc! { "delete": "orders", "deletes": [{ "q": {}, "limit": 0 }] };
        for (command, expected) in [
            (all, "removes all documents of orders"),
            (
                doc! { "update": "orders", "updates": [{ "q": {}, "u": {}, "multi": true }] },
                "changes all documents of orders",
            ),
            (doc! { "drop": "orders" }, "removes orders"),
            (
                doc! { "dropDatabase": 1 },
                "removes the selected database with",
            ),
            (
                doc! { "dropIndexes": "orders", "index": "a_1" },
                "the index a_1 of orders",
            ),
            (
                doc! { "dropIndexes": "orders", "index": "*" },
                "more than one index of orders",
            ),
            (
                doc! { "renameCollection": "shop.a", "to": "shop.b", "dropTarget": true },
                "removes the existing collection shop.b",
            ),
            (
                doc! { "aggregate": "orders", "pipeline": [{ "$match": {} }, { "$out": "x" }] },
                "replaces all documents of x",
            ),
            (
                doc! { "aggregate": "a", "pipeline": [{ "$out": { "db": "b", "coll": "c" } }] },
                "replaces all documents of b.c",
            ),
            (doc! { "shutdown": 1 }, "stops the server"),
            (doc! { "killOp": 1, "op": 5 }, "ends an operation"),
        ] {
            let danger = danger(&command, None).unwrap_or_default();
            assert!(danger.contains(expected), "{command}: {danger}");
        }
        for (command, expected) in [
            (doc! { "dropDatabase": 1 }, "removes the database crm with"),
            (doc! { "drop": "users" }, "removes crm.users with"),
            (
                doc! { "aggregate": "users", "pipeline": [{ "$out": "x" }] },
                "replaces all documents of crm.x",
            ),
        ] {
            let danger = danger(&command, Some("crm")).unwrap_or_default();
            assert!(danger.contains(expected), "{command}: {danger}");
        }
        for command in [
            doc! { "delete": "orders", "deletes": [{ "q": {}, "limit": 1 }] },
            doc! { "delete": "orders", "deletes": [{ "q": { "a": 1 }, "limit": 0 }] },
            doc! { "update": "orders", "updates": [{ "q": {}, "u": {} }] },
            doc! { "renameCollection": "shop.a", "to": "shop.b" },
            doc! { "find": "orders" },
            doc! { "aggregate": "orders", "pipeline": [{ "$merge": "x" }] },
        ] {
            assert_eq!(danger(&command, None), None, "{command}");
        }
    }

    #[test]
    fn some_commands_change_everything_or_nothing() {
        for command in [
            doc! { "insert": "a", "documents": [{}] },
            doc! { "update": "a", "updates": [{ "q": {}, "u": {}, "multi": false }] },
            doc! { "update": "a", "updates": [{ "q": {}, "u": {} }] },
            doc! { "delete": "a", "deletes": [{ "q": {}, "limit": 1 }] },
            doc! { "findAndModify": "a", "remove": true },
            doc! { "create": "a" },
            doc! { "createIndexes": "a", "indexes": [{}, {}] },
            doc! { "drop": "a" },
            doc! { "renameCollection": "shop.a", "to": "shop.b" },
            doc! { "collMod": "a" },
            doc! { "aggregate": "a", "pipeline": [{ "$match": {} }, { "$out": "b" }] },
        ] {
            assert!(is_indivisible(&command), "{command}");
        }
        let update = doc! { "q": {}, "u": {}, "multi": false };
        for command in [
            doc! {},
            doc! { "insert": "a", "documents": [{}, {}] },
            doc! { "update": "a", "updates": [{ "q": {}, "u": {}, "multi": true }] },
            doc! { "update": "a", "updates": [&update, &update] },
            doc! { "delete": "a", "deletes": [{ "q": {}, "limit": 0 }] },
            doc! { "delete": "a", "deletes": [{ "q": {} }] },
            doc! { "aggregate": "a", "pipeline": [{ "$merge": "b" }] },
            doc! { "aggregate": "a", "pipeline": [{ "$unknown": 1 }] },
            doc! { "dropDatabase": 1 },
            doc! { "dropIndexes": "a", "index": "*" },
            doc! { "bulkWrite": 1 },
            doc! { "unknown": 1 },
        ] {
            assert!(!is_indivisible(&command), "{command}");
        }
        let has_result = |stage: &str| {
            is_stored(&doc! { "aggregate": "a", "pipeline": [{ "$match": {} }, { stage: "b" }] })
        };
        assert!(has_result("$out") && has_result("$merge") && !has_result("$unknown"));
    }
}
