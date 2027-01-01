use super::*;

#[test]
fn a_password_disappears() {
    for (text, masked) in [
        (
            "CREATE ROLE ann WITH PASSWORD = 's3''cret' AND LOGIN = true",
            "CREATE ROLE ann WITH PASSWORD = <hidden> AND LOGIN = true",
        ),
        (
            "ALTER ROLE 'ann' WITH LOGIN = true AND hashed password='s3cret'; SELECT 'a'",
            "ALTER ROLE 'ann' WITH LOGIN = true AND hashed password=<hidden>; SELECT 'a'",
        ),
        (
            "CREATE USER IF NOT EXISTS ann WITH PASSWORD $$s3cret$$ SUPERUSER",
            "CREATE USER IF NOT EXISTS ann WITH PASSWORD <hidden> SUPERUSER",
        ),
        (
            "ALTER USER ann WITH /* x */ HASHED PASSWORD /* y */ 's3cret' NOSUPERUSER",
            "ALTER USER ann WITH /* x */ HASHED PASSWORD /* y */ <hidden> NOSUPERUSER",
        ),
        (
            "CREATE ROLE ann WITH ACCESS FROM CIDRS {'home'} AND ACCESS TO DATACENTERS {'DC1'} \
             AND PASSWORD = 's3cret'",
            "CREATE ROLE ann WITH ACCESS FROM CIDRS {'home'} AND ACCESS TO DATACENTERS {'DC1'} \
             AND PASSWORD = <hidden>",
        ),
        // The server rejects the next statements, but the history keeps them.
        (
            "CREATE ROLE ann WITH PASSWORD = s3cret!x AND LOGIN = true",
            "CREATE ROLE ann WITH PASSWORD = <hidden> AND LOGIN = true",
        ),
        (
            "CREATE ROLE ann WITH PASWORD = \"s3cret\"",
            "CREATE ROLE ann WITH PASWORD = <hidden>",
        ),
        (
            "CREATE ROLE ann WITH OPTIONS = {'a': 'b', 'bind_password': 's3cret'}",
            "CREATE ROLE ann WITH OPTIONS = {'a': 'b', 'bind_password': <hidden>}",
        ),
        (
            "UPDATE users SET password = 's3cret', name = 'a' WHERE id = 1",
            "UPDATE users SET password = <hidden>, name = 'a' WHERE id = 1",
        ),
        (
            "UPDATE users SET \"Password\" = 's3cret' WHERE id = 1",
            "UPDATE users SET \"Password\" = <hidden> WHERE id = 1",
        ),
        (
            "-- don't: ALTER ROLE a WITH PASSWORD = 's3cret' AND LOGIN = true\nSELECT 'a'",
            "-- don't: ALTER ROLE a WITH PASSWORD = <hidden> AND LOGIN = true\nSELECT 'a'",
        ),
        (
            "/* CREATE USER a WITH PASSWORD 's3cret' */ SELECT 1",
            "/* CREATE USER a WITH PASSWORD <hidden> */ SELECT 1",
        ),
        (
            "LOGIN ann 's3cret'\nSELECT 1; login bob s3cret;x",
            "LOGIN ann <hidden>\nSELECT 1; login bob <hidden>",
        ),
        (
            "INSERT INTO a (b) VALUES ('https://app:s3cret@host/x')",
            "INSERT INTO a (b) VALUES ('https://app:<hidden>@host/x')",
        ),
    ] {
        assert_eq!(mask(text), masked, "{text}");
        assert_eq!(mask(masked), masked);
    }
}

#[test]
fn a_text_without_a_password_stays() {
    for text in [
        "",
        "SELECT 'the password' FROM a; -- the password of the user\nSELECT 1",
        "CREATE TABLE users (id int PRIMARY KEY, password text)",
        "LIST ROLES",
        "CREATE ROLE ann WITH SUPERUSER = true\n AND\nLOGIN = true AND OPTIONS = {'a': 'b'}",
        "LOGIN ann;",
        "UPDATE users SET password = null WHERE id = 1",
    ] {
        assert_eq!(mask(text), text);
    }
}

#[test]
fn a_part_of_a_statement_has_no_password() {
    for text in [
        "CREATE ROLE ann WITH PASSWORD = 's3cret' AND LOGIN = true",
        "CREATE ROLE ann WITH HASHED PASSWORD = 's3cret' AND LOGIN = true",
        "CREATE USER ann WITH PASSWORD 's3cret' SUPERUSER",
        "ALTER USER 'ann' WITH PASSWORD $$s3cret$$ SUPERUSER",
        "SELECT 1; /* CREATE ROLE ann WITH PASSWORD = 's3cret' */ SELECT 2",
        "-- CREATE ROLE ann WITH PASSWORD = 's3cret'",
        "LOGIN ann 's3cret'",
        "UPDATE users SET password = 's3cret' WHERE id = 1",
    ] {
        let start = text.find("s3cret").unwrap();
        for end in start + 2..=text.len() {
            let masked = mask(&text[..end]);
            assert!(!masked.contains("s3") && masked.contains(MASK), "{masked}");
        }
    }
    // A quotation mark is missing, or the password contains one.
    for text in [
        "SELECT 'a; CREATE ROLE ann WITH PASSWORD = 's3cret' AND LOGIN = true",
        "CREATE ROLE 'ann WITH PASSWORD = 's3cret'",
        "CREATE ROLE \"ann WITH PASSWORD = 's3cret' AND LOGIN = true",
        "CREATE ROLE ann WITH PASSWORD = 'it's3cret' AND LOGIN = true",
        "CREATE ROLE ann WITH PASSWORD = 'it's3cret'x' AND LOGIN = true",
        "UPDATE users SET password = 'it's3cret' WHERE id = 1",
        "/* CREATE ROLE ann WITH PASSWORD = 's3cret'",
    ] {
        assert!(!mask(text).contains("s3"), "{}", mask(text));
    }
}

#[test]
fn an_explanation_has_no_password() {
    let secrets = Secrets::of("UPDATE users SET password = 's3''cret' WHERE id = 1");
    assert!(!secrets.is_empty());
    for explanation in [
        "Invalid STRING constant (s3'cret) for \"password\"",
        "Invalid STRING constant ('s3''cret') for \"password\"",
    ] {
        let hidden = secrets.hide(explanation);
        assert_eq!(
            hidden,
            "Invalid STRING constant (<hidden>) for \"password\""
        );
    }
    let secrets = Secrets::of("SELECT 'a' FROM b");
    assert!(secrets.is_empty());
    assert_eq!(secrets.hide("a"), "a");
}
