//! The failures that the server reports.

use serde_json::{Value, json};

/// The start of the types that belong to DynamoDB.
const DYNAMODB: &str = "com.amazonaws.dynamodb.v20120810";
const CONDITION: &str = "The conditional request failed";

/// The JSON of a failure.
#[derive(Clone, Debug)]
pub struct Failure(pub Value);

fn failure(kind: &str, message: &str) -> Failure {
    Failure(json!({ "__type": kind, "message": message }))
}

/// Creates a failure for a request that the server cannot use.
pub fn invalid(message: &str) -> Failure {
    failure("com.amazon.coral.validate#ValidationException", message)
}

/// Creates a failure for a statement with a mistake in its text.
pub fn malformed(reason: &str, text: &str, position: usize) -> Failure {
    let before = &text[..position];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |end| end + 1);
    let column = before[start..].chars().count() + 1;
    invalid(&format!(
        "Statement wasn't well formed, can't be processed: {reason} at line {line}, column \
         {column}"
    ))
}

pub fn missing_table(name: &str) -> Failure {
    failure(
        &format!("{DYNAMODB}#ResourceNotFoundException"),
        &format!("Requested resource not found: Table: {name} not found"),
    )
}

pub fn unknown_operation() -> Failure {
    Failure(json!({ "__type": "com.amazon.coral.service#UnknownOperationException" }))
}

pub fn failed_condition() -> Failure {
    let kind = format!("{DYNAMODB}#ConditionalCheckFailedException");
    failure(&kind, CONDITION)
}

pub fn duplicate_item() -> Failure {
    failure(
        &format!("{DYNAMODB}#DuplicateItemException"),
        "Duplicate primary key exists in table",
    )
}

/// Creates the failure of a transaction. Each change has a flag for its failed condition.
pub fn canceled(failed: &[bool]) -> Failure {
    let code = |failed: &bool| match failed {
        true => "ConditionalCheckFailed",
        false => "None",
    };
    let codes: Vec<&str> = failed.iter().map(code).collect();
    let reasons = failed.iter().map(|failed| match failed {
        true => json!({ "Code": code(failed), "Message": CONDITION }),
        false => json!({ "Code": code(failed) }),
    });
    Failure(json!({
        "__type": format!("{DYNAMODB}#TransactionCanceledException"),
        "Message": format!(
            "Transaction cancelled, please refer cancellation reasons for specific reasons [{}]",
            codes.join(", ")
        ),
        "CancellationReasons": reasons.collect::<Vec<Value>>(),
    }))
}
