use super::{super::failure::SYNTAX, *};

fn rejection(text: &str, code: &str, message: &str) -> Error {
    let error = Error::Server(ServerError {
        code: code.to_owned(),
        message: message.to_owned(),
        detail: Some(message.to_owned()),
        ..ServerError::default()
    });
    explain(error, &Sent::new(text), text, &Secrets::of(text))
}

#[test]
fn a_syntax_error_has_a_position_in_the_text_of_the_user() {
    for (text, message, part) in [
        ("SELECT * FORM a", "line 1:9 no viable alternative", "FORM"),
        (
            "-- a\n desc x TABLE b",
            "line 1:11 mismatched input",
            "TABLE",
        ),
        ("SELECT '😀'\n FORM a", "line 2:1 x", "FORM"),
        ("SELECT", "line 1:6 x", ""),
    ] {
        let Error::Syntax(problem) = rejection(text, SYNTAX, message) else {
            panic!("{text}: the error has no position");
        };
        assert_eq!(&text[problem.range], part, "{text}");
        assert!(message.ends_with(&problem.message));
    }
}

#[test]
fn an_error_has_no_password() {
    let text = "CREATE ROLE ann WITH PASSWORD = 's3cret' ANT LOGIN = true";
    // The server adds brackets to the statement.
    let message = "line 1:41 mismatched input 'ANT' (...PASSWORD = ['s3cre]t' ANT LOGIN...)";
    let error = rejection(text, SYNTAX, message);
    assert!(matches!(&error, Error::Syntax(problem) if &text[problem.range.clone()] == "ANT"));
    assert!(!format!("{error} {error:?}").contains("s3"), "{error:?}");
    let error = rejection(text, "2200", "The password s3cret is not valid");
    assert!(!format!("{error} {error:?}").contains("s3"), "{error:?}");
    assert!(error.to_string().contains("is not valid"));
    for error in [
        Error::Incomplete("s3cret".to_owned()),
        Error::ConnectionLost("s3cret".to_owned()),
        Error::NotPossible("s3cret".to_owned()),
    ] {
        let error = explain(error, &Sent::new(text), text, &Secrets::of(text));
        assert!(error.to_string().contains("<hidden>"), "{error:?}");
        assert!(!error.to_string().contains("s3"), "{error:?}");
    }
}

#[test]
fn the_type_for_reading_refuses_every_change() {
    for text in [
        "DROP TABLE a",
        "SELECT 1; DROP TABLE a",
        "/* SELECT */ DELETE FROM a WHERE b = 1",
        "BEGIN TRANSACTION SELECT * FROM a; COMMIT TRANSACTION",
        "USE a",
        "",
    ] {
        assert_eq!(Read::command(text).unwrap_err(), Error::Protected);
    }
    let read = Read::command("SELECT * FROM a").unwrap();
    assert_eq!(read.text(), "SELECT * FROM a");
}

#[test]
fn only_a_change_of_the_schema_changes_the_names() {
    for text in [
        "CREATE TABLE shop.a (b int PRIMARY KEY)",
        "/* a */ create keyspace shop WITH replication = {'class': 'SimpleStrategy'}",
        "ALTER TABLE a ADD c int",
        "DROP MATERIALIZED VIEW by_day",
        // Nobody knows what the other texts do.
        "RENAME TABLE a TO b",
        "INSERT INTO a (b) VALUES ('c",
        "INSERT INTO a (b) VALUES (1); DROP TABLE a",
        "\"INSERT\" INTO a (b) VALUES (1)",
        "",
    ] {
        assert!(changes_names(text), "{text}");
    }
    for text in [
        "SELECT * FROM a",
        "DESC TABLES",
        "LIST ROLES",
        "-- DROP TABLE a\ninsert into a (b) VALUES ('CREATE TABLE c')",
        "UPDATE a SET b = 1 WHERE c = 2",
        "DELETE FROM a WHERE b = 1",
        "TRUNCATE TABLE a",
        "BEGIN BATCH INSERT INTO a (b) VALUES (1); DELETE FROM a WHERE b = 2; APPLY BATCH",
        "GRANT SELECT ON KEYSPACE shop TO ann",
        "REVOKE SELECT ON KEYSPACE shop FROM ann",
    ] {
        assert!(!changes_names(text), "{text}");
    }
}
