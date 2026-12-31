use super::*;

const ANSWER: &str = r#"{"data":{"fields":["n","\"values\":["],"values":[[{"$type":"Integer","_value":"1"},{"$type":"String","_value":"a]\\\"}["}] , [{"$type":"List","_value":[]},{"$type":"Null","_value":null}]]},"counters":{"nodesCreated":2,"containsUpdates":true},"queryPlan":{"data":{"values":[[1]]}},"bookmarks":["FB:1"]}"#;

#[test]
fn the_parts_of_an_answer_can_have_any_size() {
    for size in 1..ANSWER.len() {
        let mut splitter = Splitter::default();
        let mut rows = Vec::new();
        for chunk in ANSWER.as_bytes().chunks(size) {
            rows.extend(splitter.push(chunk).unwrap());
        }
        let expected = [
            vec![Data::integer(1), Data::text("a]\\\"}[")],
            vec![Data::Array(Vec::new()), Data::Null],
        ];
        assert_eq!(rows, expected);
        let fields = splitter.fields().unwrap();
        assert_eq!(*fields, ["n".to_owned(), "\"values\":[".to_owned()]);
        let mut summary = splitter.finish().unwrap();
        assert_eq!(summary.counters.as_ref().unwrap().nodes_created, 2);
        assert_eq!(summary.bookmarks, Some(vec!["FB:1".to_owned()]));
        assert_eq!(
            summary.plan().unwrap().to_text(),
            r#"{"data": {"values": [[1]]}}"#
        );
    }
}

#[test]
fn the_names_of_the_columns_come_before_the_first_row() {
    let mut splitter = Splitter::default();
    splitter.push(br#"{"data":{"fields":["n"]"#).unwrap();
    assert!(splitter.fields().is_none());
    let rows = splitter.push(br#","values":[["#).unwrap();
    assert!(rows.is_empty());
    assert_eq!(*splitter.fields().unwrap(), ["n".to_owned()]);
}

#[test]
fn an_answer_without_rows_has_a_summary() {
    let mut splitter = Splitter::default();
    let text = r#"{"errors":[{"code":"Neo.ClientError.Statement.SyntaxError","message":"no"}]}"#;
    assert!(splitter.push(text.as_bytes()).unwrap().is_empty());
    assert!(splitter.fields().is_none());
    assert_eq!(splitter.finish().unwrap().errors[0].message, "no");

    let mut splitter = Splitter::default();
    splitter.push(b"<html>").unwrap();
    assert!(splitter.finish().is_err());
}

fn problem(code: &str, message: &str) -> Problem {
    Problem {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

const SYNTAX: &str = "Neo.ClientError.Statement.SyntaxError";

#[test]
fn an_error_has_a_position_in_the_text_of_the_user() {
    let sent = "EXPLAIN RETURN '😀日'\nRETRN 1";
    let origin = "EXPLAIN ".len()..sent.len();
    let offset = sent[..sent.find("RETRN").unwrap()].encode_utf16().count();
    let message =
        format!("Invalid input 'RETRN' (line 2, column 1 (offset: {offset}))\n\"RETRN 1\"\n ^");
    let Error::Server(error) = problem(SYNTAX, &message).explain(sent, &origin) else {
        panic!("the server rejected the statement");
    };
    assert_eq!(error.message, "Invalid input 'RETRN'");
    assert_eq!((error.position, error.line), (Some(12), Some(1)));

    // The position belongs to a part that Yorozu added.
    let message = "Bad (line 1, column 1 (offset: 0))";
    let Error::Server(error) = problem(SYNTAX, message).explain(sent, &origin) else {
        panic!("the server rejected the statement");
    };
    assert_eq!((error.position, error.line), (None, None));
    assert_eq!(error.message, "Bad");
    assert_eq!(error.code, SYNTAX);
}

#[test]
fn only_a_rejected_sign_in_is_an_authentication() {
    let explain = |code: &str| problem(code, "The text.").explain("", &(0..0));
    let code = "Neo.ClientError.Security.Unauthorized";
    assert_eq!(explain(code), Error::Authentication("The text.".to_owned()));
    // The user signed in, but the user does not have the privilege.
    assert!(matches!(
        explain("Neo.ClientError.Security.Forbidden"),
        Error::Server(_)
    ));
}

#[test]
fn the_changes_have_sentences() {
    let message = |counters: Counters| counters.to_string();
    let counters = Counters {
        nodes_created: 2,
        relationships_created: 1,
        ..Counters::default()
    };
    assert_eq!(message(counters), "Created 2 nodes and 1 relationship.");
    let counters = Counters {
        nodes_created: 1,
        relationships_created: 1,
        indexes_added: 2,
        nodes_deleted: 1000,
        properties_set: 3,
        labels_added: 1,
        ..Counters::default()
    };
    assert_eq!(
        message(counters),
        "Created 1 node, 1 relationship, and 2 indexes. Deleted 1000 nodes. Set 3 properties. \
         Added 1 label."
    );
    assert_eq!(
        message(Counters::default()),
        "The statement changed nothing."
    );
    let counters = Counters {
        system_updates: 1,
        ..Counters::default()
    };
    assert_eq!(message(counters), "The server performed the command.");
}

#[test]
fn only_a_warning_is_a_message() {
    let text = r#"{"notifications":[
        {"code":"a","title":"The label does not exist.","description":"No label X.","severity":"WARNING","position":null},
        {"code":"b","title":"Slow","description":"A product.","severity":"INFORMATION"}]}"#;
    let mut splitter = Splitter::default();
    splitter.push(text.as_bytes()).unwrap();
    let warnings: Vec<String> = splitter.finish().unwrap().warnings().collect();
    assert_eq!(warnings, ["The label does not exist. No label X."]);
}
