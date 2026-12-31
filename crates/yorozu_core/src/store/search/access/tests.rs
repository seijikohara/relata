use super::{super::request::Checked, *};

fn message(line: &str, body: Option<&str>) -> Message {
    let (method, path) = line.split_once(' ').unwrap();
    let mut message = Message::new(method.parse().unwrap(), path);
    message.body = body.map(str::to_owned);
    message
}

/// Returns whether a message changes something on the newest servers of both products.
fn rate(message: &Message) -> Access {
    let releases = [Release::elasticsearch(9, 2), Release::open_search(3, 10)];
    let is_reading = |release| super::rate(message, release) == Access::Read;
    match releases.into_iter().any(is_reading) {
        true => Access::Read,
        false => Access::Write,
    }
}

fn access(line: &str) -> Access {
    rate(&message(line, None))
}

fn sql(line: &str, text: &str) -> Access {
    let body = format!("{{\"query\": {}}}", Data::text(text).to_text());
    rate(&message(line, Some(&body)))
}

#[test]
fn the_known_operations_read() {
    for line in [
        "GET /",
        "HEAD /",
        "HEAD /orders",
        "GET /orders/_doc/1?refresh=true",
        "GET /orders/_search?q=a%2Fb",
        "GET /_cat/indices?format=json",
        "GET /_cat/",
        "GET /_cluster/settings",
        "GET /_search/scroll",
        "GET /_tasks?detailed",
        "GET /.kibana/_mapping",
        "GET /%E6%B3%A8%E6%96%87/_doc/a%2Fb",
        "GET /_security/user",
        "GET /_plugins/_security/api/roles",
        "POST /_search",
        "POST /_search?scroll=1m",
        "POST /orders/_search",
        "POST /a,b-*,-c/_search",
        "POST /_all/_search",
        "POST /cluster:a/_search",
        "POST /%3Clogs-%7Bnow%2Fd%7D%3E/_search",
        "POST /%E6%B3%A8%E6%96%87/_count",
        "POST /_msearch",
        "POST /orders/_msearch/template",
        "POST /_mget",
        "POST /orders/_field_caps?fields=*",
        "POST /orders/_validate/query?explain=true",
        "POST /orders/_explain/a%2Fb",
        "POST /_analyze",
        "POST /orders/_termvectors",
        "POST /orders/_termvectors/1",
        "POST /_mtermvectors",
        "POST /orders/_rank_eval",
        "POST /_render/template",
        "POST /_render/template/mine",
        "POST /_search/template",
        "POST /_search_shards",
        "POST /orders/_terms_enum",
        "POST /orders/_eql/search",
        "POST /_query",
        "POST /_query?format=csv",
        // These requests keep a state of the server, but they change no data.
        "POST /_search/scroll",
        "POST /orders/_pit?keep_alive=5m",
        "POST /_all/_pit",
        "POST /orders/_search/point_in_time?keep_alive=5m",
    ] {
        assert_eq!(access(line), Access::Read, "{line}");
    }
}

/// An older server, or the other product, can read such a path as the name of a document. It
/// then creates an index.
#[test]
fn some_operations_belong_to_a_product_and_a_version() {
    let elastic = Release::elasticsearch;
    let open = Release::open_search;
    let unknown = [
        Release::without_version(true),
        Release::without_version(false),
    ];
    for (line, reading, changing) in [
        (
            "POST /a/_search/point_in_time?keep_alive=5m",
            vec![open(2, 4), open(3, 10), unknown[1]],
            vec![elastic(7, 17), elastic(9, 2), unknown[0]],
        ),
        (
            "POST /a/_pit?keep_alive=5m",
            vec![elastic(7, 12), elastic(9, 2), unknown[0]],
            vec![open(2, 4), open(3, 10), unknown[1]],
        ),
        (
            "POST /a/_eql/search",
            vec![elastic(7, 12), unknown[0]],
            vec![open(3, 10), unknown[1]],
        ),
        (
            "POST /a/_terms_enum",
            vec![elastic(7, 14), elastic(8, 0)],
            vec![elastic(7, 13), open(3, 10), unknown[0], unknown[1]],
        ),
        (
            "POST /_query",
            vec![elastic(8, 11), elastic(9, 0)],
            vec![elastic(7, 17), elastic(8, 10), open(3, 10), unknown[0]],
        ),
        (
            "POST /a/_search",
            vec![elastic(7, 12), open(2, 4), unknown[0], unknown[1]],
            vec![],
        ),
    ] {
        for release in reading {
            let access = super::rate(&message(line, None), release);
            assert_eq!(access, Access::Read, "{line} {release:?}");
        }
        for release in changing {
            let access = super::rate(&message(line, None), release);
            assert_eq!(access, Access::Write, "{line} {release:?}");
        }
    }
}

#[test]
fn everything_else_changes() {
    for line in [
        "PUT /orders",
        "DELETE /orders",
        "PATCH /_plugins/_security/api/roles",
        "OPTIONS /",
        "POST /",
        "POST /orders",
        "POST /orders/_doc",
        "POST /orders/_doc/_search",
        "POST /orders/_update/1",
        "POST /_bulk",
        "POST /orders/_delete_by_query",
        "POST /orders/_update_by_query",
        "POST /_reindex",
        "POST /_aliases",
        "POST /_cache/clear",
        "POST /orders/_open",
        "POST /_scripts/mine/_search",
        "POST /_tasks/a:1/_cancel",
        // The server keeps the result in an index.
        "POST /_async_search",
        "POST /orders/_async_search",
        "POST /_query/async",
        "POST /_plugins/_ppl",
        "GET /_plugins/_ppl",
        "POST /_plugins/_ppl/_explain",
        // The operation needs an index or an identifier.
        "POST /_explain/1",
        "POST /orders/_explain",
        "POST /_terms_enum",
        "POST /orders/_query",
        "POST /orders/_plugins/_ppl",
        "POST /orders/_search/1",
        "PUT /orders/_search",
        "POST /_pit",
        "POST /orders/_pit/1",
        "POST /_search/point_in_time",
        "POST /orders/_search/scroll",
        "POST /_search/scroll/1",
        "PUT /orders/_pit",
        "DELETE /_pit",
        "DELETE /_search/scroll",
        "DELETE /_search/point_in_time",
        "DELETE /_search/point_in_time/_all",
        "GET orders",
    ] {
        assert_eq!(access(line), Access::Write, "{line}");
    }
}

#[test]
fn a_request_with_get_can_change_something() {
    for line in [
        "GET /_refresh",
        "GET /orders/_refresh",
        "GET /orders/_flush",
        "GET /_flush/synced",
        "GET /_forcemerge",
        "GET /orders/_forcemerge?max_num_segments=1",
        "GET /_cache/clear",
        "GET /orders/_upgrade",
        "GET /orders/_open",
        "GET /orders/_close",
        "HEAD /_refresh",
        "HEAD /orders/_flush",
        "GET /_security/enroll/kibana",
        "GET /_security/enroll/node",
        "GET /_plugins/_notifications/feature/test/abc",
        "GET /_plugins/_knn/warmup/orders",
        "GET /_plugins/%5Fknn/warmup/a,b",
        "GET /_plugins/_sql?sql=DELETE%20FROM%20orders",
        "GET /_opendistro/_sql?sql=DELETE%20FROM%20orders",
        "GET /_sql",
    ] {
        assert_eq!(access(line), Access::Write, "{line}");
    }
}

#[test]
fn a_disguised_path_is_a_change() {
    for line in [
        // The percent-encoding hides the name of the operation.
        "POST /orders/%5Fdelete_by_query",
        "POST /orders/%5fdelete%5Fby%5Fquery",
        "POST /orders/%255Fdelete_by_query",
        "POST /orders/%5Fsearch",
        "GET /orders/%5Frefresh",
        "GET /orders/%255Frefresh",
        "GET /orders/%25255Frefresh",
        "GET /orders%2F_refresh",
        "GET /orders%252F_refresh",
        "GET /orders%5C_refresh",
        "GET /_ref%72esh",
        "GET /_refresh%3Fa",
        "GET /_refresh%20",
        "GET /_refresh;a=b",
        "GET /_plugins/%5Fsql?sql=DELETE",
        "GET /_plugins/%255Fsql?sql=DELETE",
        // Too many layers.
        "GET /%2525252525255Frefresh",
        // A path to another folder.
        "GET /a/../_refresh",
        "GET /a/../orders",
        "GET /./orders",
        "GET /a/..",
        "GET /a/%2e%2e/orders",
        "GET /a/%2E%2E/orders",
        "GET /a/.%2e/orders",
        "GET /a/%252e%252e/orders",
        "GET /a/..%2Forders",
        "GET /a/..;/orders",
        "GET /a/%2e/orders",
        "POST /a%2F..%2Forders/_search",
        "POST /../orders/_search",
        // Empty parts.
        "GET //",
        "GET //_refresh",
        "GET /orders//_refresh",
        "GET //orders",
        "GET /orders//",
        "GET /_refresh/",
        "GET /orders/_refresh/",
        "POST //_search",
        "POST /orders//_search",
        "POST /orders/_search/",
        "POST /orders/_delete_by_query/",
        // The names of the server have small letters.
        "POST /orders/_SEARCH",
        "GET /orders/_REFRESH",
        "GET /orders/_Refresh",
        "GET /_PLUGINS/_SQL?sql=DELETE",
        // The parameters do not choose the operation.
        "POST /orders/_delete_by_query?/_search",
        "POST /orders/_delete_by_query?x=/orders/_search",
        "GET /_refresh?pretty",
        "GET /_refresh?/_search",
        // The name of the index contains another operation.
        "POST /_delete_by_query/_search",
        "POST /%5Fdelete_by_query/_search",
        "POST /orders%2F_delete_by_query/_search",
        "POST /orders%252F_delete_by_query/_search",
        "POST /orders;/_search",
        "POST /_render/template/%5Fx",
        "POST /orders/_explain/a%2F_update",
        // A wrong code.
        "GET /orders/%",
        "GET /orders/%zz",
        "GET /orders/%+5",
    ] {
        assert_eq!(access(line), Access::Write, "{line}");
    }
}

#[test]
fn one_statement_with_sql_can_read() {
    for text in [
        "SELECT * FROM orders",
        "  \n\tselect 1;",
        "SELECT(1)",
        "SELECT /* a comment */ 1 -- the end",
        "SELECT \"delete\" FROM orders WHERE a = 'DELETE'",
        "SHOW TABLES LIKE %",
        "Describe orders",
        "EXPLAIN SELECT 1",
        "EXPLAIN (PLAN ANALYZED) SELECT 1",
    ] {
        for line in ["POST /_sql", "POST /_plugins/_sql?format=jdbc", "GET /_sql"] {
            assert_eq!(sql(line, text), Access::Read, "{line} {text}");
        }
    }
    for text in [
        "",
        "DELETE FROM orders",
        "delete from orders",
        "SELECTED",
        "SELECT_1",
        "SELECTé",
        "ＳＥＬＥＣＴ 1",
        "/* SELECT */ DELETE FROM orders",
        "/* a */ SELECT 1",
        "-- SELECT\nDELETE FROM orders",
        "# SELECT\nDELETE FROM orders",
        "/*! DELETE */ SELECT 1",
        "(DELETE FROM orders)",
        "(SELECT 1)",
        "((SELECT 1))",
        "WITH a AS (SELECT 1) DELETE FROM orders",
        "WITH a AS (SELECT 1) SELECT * FROM a",
        ";DELETE FROM orders",
        "SELECT 1; DELETE FROM orders",
        "SELECT 1;;",
        "SELECT 1 /* ; */",
        "EXPLAIN DELETE FROM orders",
        "EXPLAIN /**/delete FROM orders",
        "\u{feff}SELECT 1",
        "\0SELECT 1",
        "INSERT INTO orders SELECT 1",
        "UPDATE orders SET a = 1",
    ] {
        for line in ["POST /_sql", "POST /_plugins/_sql", "GET /_plugins/_sql"] {
            assert_eq!(sql(line, text), Access::Write, "{line} {text}");
        }
    }
}

#[test]
fn a_refused_statement_has_an_explanation() {
    let refused = |line: &str, body: &str| {
        let release = Release::open_search(3, 10);
        let request = Checked::new(message(line, Some(body)), release, None);
        request.unwrap_err()
    };
    for text in [
        "DELETE FROM a",
        "(SELECT 1)",
        "WITH a AS (SELECT 1) SELECT 1",
    ] {
        let body = format!("{{\"query\": \"{text}\"}}");
        let error = refused("POST /_plugins/_sql", &body);
        assert_eq!(error, Error::NotPossible(SQL_REFUSAL.to_owned()), "{text}");
    }
    let read = r#"{"query": "SELECT 1"}"#;
    assert_eq!(refused("POST /_sql/translate", read), Error::Protected);
    assert_eq!(refused("POST /orders/_doc", read), Error::Protected);
    assert_eq!(refused("POST /_sql", "{}"), Error::Protected);
}

#[test]
fn a_statement_has_one_place() {
    let read = r#"{"query": "SELECT 1"}"#;
    for line in [
        // The parameter could replace the body.
        "POST /_sql?source=%7B%7D",
        "POST /_plugins/_sql?sql=DELETE%20FROM%20a",
        "GET /_plugins/_sql?sql=DELETE%20FROM%20a",
        "GET /_plugins/_sql?s%71l=DELETE",
        "POST /_plugins/_sql?format=json&sql=DELETE",
        // Other operations with SQL.
        "POST /_sql/close",
        "POST /_sql/translate",
        "POST /_plugins/_sql/_explain",
        "POST /_plugins/_sql/close",
        "POST /_opendistro/_sql",
        "POST /orders/_sql",
        "POST /_sql/",
        "GET /_sql/",
        "PUT /_sql",
    ] {
        assert_eq!(rate(&message(line, Some(read))), Access::Write, "{line}");
    }
    for body in [
        "{}",
        r#"{"cursor": "abc"}"#,
        r#"{"query": "DELETE FROM a", "query": "SELECT 1"}"#,
        r#"{"query": "SELECT 1", "query": "DELETE FROM a"}"#,
        r#"{"query": "SELECT 1", "qu\u0065ry": "DELETE FROM a"}"#,
        r#"{"query": "\u0044ELETE FROM a"}"#,
        r#"{"query": ["SELECT 1"]}"#,
        r#"[{"query": "SELECT 1"}]"#,
        // The server can read another form of JSON in another way.
        "{query: 'SELECT 1'}",
        "{\"query\": \"SELECT 1\"} {\"query\": \"DELETE FROM a\"}",
        "/* a */ {\"query\": \"SELECT 1\"}",
    ] {
        let message = message("POST /_plugins/_sql", Some(body));
        assert_eq!(rate(&message), Access::Write, "{body}");
    }
    let body = r#"{"query": "SELECT ?", "params": [1], "fetch_size": 5}"#;
    assert_eq!(rate(&message("POST /_sql", Some(body))), Access::Read);
    let mut lines = message("POST /_sql", Some(read));
    lines.is_lines = true;
    assert_eq!(rate(&lines), Access::Write);
}

const EQL: &str = r#"{"query": "any where true"}"#;

#[test]
fn a_result_that_stays_on_the_server_is_a_change() {
    let sql = r#"{"query": "SELECT 1"}"#;
    let ppl = r#"{"query": "source=a"}"#;
    for (line, body) in [
        ("POST /a/_eql/search", EQL),
        ("GET /a/_eql/search", EQL),
        ("POST /_query", EQL),
        ("POST /_sql", sql),
        ("POST /_plugins/_sql", sql),
        ("POST /_plugins/_ppl", ppl),
    ] {
        assert_eq!(rate(&message(line, Some(body))), Access::Read, "{line}");
        for name in ["keep_on_completion", "wait_for_completion_timeout"] {
            // The value does not decide.
            let long = body.replacen('{', &format!("{{\"{name}\": false, "), 1);
            assert_eq!(rate(&message(line, Some(&long))), Access::Write, "{long}");
            let hidden = long
                .replace("_on_", "\\u005fon_")
                .replace("_for_", "\\u005Ffor_");
            assert_eq!(
                rate(&message(line, Some(&hidden))),
                Access::Write,
                "{hidden}"
            );
            for parameter in [
                name.to_owned(),
                format!("{name}=true"),
                name.replace('_', "%5F"),
            ] {
                let line = format!("{line}?pretty&{parameter}");
                assert_eq!(rate(&message(&line, Some(body))), Access::Write, "{line}");
            }
        }
        for body in ["{", "[]", "{query: 1}", "{} {}", "/* a */ {}"] {
            assert_eq!(
                rate(&message(line, Some(body))),
                Access::Write,
                "{line} {body}"
            );
        }
    }
    // The parameter can replace the body.
    let line = "POST /a/_eql/search?source=%7B%22keep_on_completion%22%3Atrue%7D";
    assert_eq!(access(line), Access::Write);
    // Only the outer names count. Other requests have no such option.
    let body = r#"{"query": "keep_on_completion", "filter": {"keep_on_completion": 1}}"#;
    let request = message("POST /a/_eql/search", Some(body));
    assert_eq!(rate(&request), Access::Read);
    let request = message("POST /a/_search", Some(r#"{"keep_on_completion": true}"#));
    assert_eq!(rate(&request), Access::Read);
}

fn ppl(text: &str) -> Access {
    let body = format!("{{\"query\": {}}}", Data::text(text).to_text());
    let request = message("POST /_plugins/_ppl?format=jdbc", Some(&body));
    let access = rate(&request);
    let elastic = super::rate(&request, Release::elasticsearch(9, 2));
    assert_eq!(elastic, Access::Write);
    access
}

#[test]
fn a_query_with_ppl_can_read() {
    for text in [
        "source=a",
        "  SEARCH source = a b='c' | WHERE d > 1 | sort - d | head 5",
        "index=a | stats count() by b | fields b",
        "source=a | where b = 'x | rest' or c = \"kmeanss\" | fields `d | rest`",
        "source=a | where b = 'it''s | rest' and c = 'a\\' | rest' | head",
        "source=a // | rest 'x'\n| head /* | rest [ */ 1",
        "source=a // one \\\n | rest\n| head",
        "source=a |/**/where/**/b=1",
        "source=a | left join left=l right=r on l.b = r.b [ source=c | head 1 ] | LEFT SEMI JOIN d e",
        "source=a | where b in [ source=c | fields b ] and exists [search source=d]",
        "source=a | append [ | where b=1 ] | appendcol [ stats count() ]",
        "source=a | foreach b* [ eval <<FIELD>> = <<FIELD>> + 1 ]",
        "| multisearch [search source=a] [source=b | head 1]",
        "| makeresults count=2",
        "describe a | fields TYPE_NAME",
        "show datasources",
        "explain source=a | head",
        "explain extended describe a",
        "source=html | where admin = adx | fields ml_x, x_ad",
    ] {
        assert_eq!(ppl(text), Access::Read, "{text}");
    }
}

#[test]
fn a_query_with_ppl_can_change_something() {
    for text in [
        "source=a | fields x | ml action='train' algorithm='kmeans'",
        "source=a | ML action = train",
        "source=a | kmeans centroids=2",
        "source=a | AD time_field='t'",
        // The words count at every place.
        "source=ml",
        "source=ml-logs",
        "source=a | where b = 'an ad'",
        "source=a // ml",
        "source=a | fields `kmeans`",
        // The server finds the command in another way than Yorozu could expect.
        "source=a | kmean\u{17f} centroids=2",
        "source=a | m/**/l",
        "",
        " ",
        "a",
        "a=1 source=b",
        "delete source=a",
        "source=a | rest '/_cluster/health'",
        "| rest '/_cluster/health'",
        "explain rest '/_cluster/health'",
        "explain",
        "source=a | outputlookup b",
        "source=a | append [ outputlookup b ]",
        "source=a | append [ | outputlookup b ]",
        "source=a | appendcol [ head | outputlookup b ]",
        "source=a | left outputlookup b",
        "source=a | left",
        "source=a | head outputlookup b | wherever c",
        "source=a | (where b)",
        "source=a | 'where' b",
        "source=a | - where b",
        "source=a || head",
        "source=a |",
        "source=a | where multi_match(['b'], 'c')",
        "source=a | where b = 'c",
        "source=a | where b = \"c",
        "source=a | where `b = 1",
        "source=a | where b = 'c\\'",
        "source=a /* b",
        "source=a // ' \n | outputlookup b // '",
        "source=a /* ' */ | outputlookup b /* ' */",
    ] {
        assert_eq!(ppl(text), Access::Write, "{text}");
    }
}

#[test]
fn a_refused_query_with_ppl_has_an_explanation() {
    let refused = |text: &str| {
        let body = format!("{{\"query\": {}}}", Data::text(text).to_text());
        let request = message("POST /_plugins/_ppl", Some(&body));
        let error = Checked::new(request, Release::open_search(3, 10), None).unwrap_err();
        assert!(matches!(error, Error::NotPossible(_)), "{error:?}");
        error.to_string()
    };
    assert_eq!(
        refused("source=a | ML action='train'"),
        "The connection is protected, so it accepts only a PPL query that is certain to read. The \
         query contains the word ML. The command ml can train or store a model. To run the query, \
         allow changes."
    );
    for (text, part) in [
        (
            "source=a | outputLookup b",
            " Yorozu does not know if the command outputLookup only reads. ",
        ),
        (
            "source=a |",
            " A command is missing at the start, or after one of the signs | and [. ",
        ),
        (
            "source=a | where b = 'c",
            " A text or a comment in the query has no end. ",
        ),
    ] {
        let error = refused(text);
        assert!(error.contains(part), "{error}");
    }
    let kept = r#"{"query": "source=a", "wait_for_completion_timeout": "1s"}"#;
    let request = message("POST /_plugins/_ppl", Some(kept));
    let error = Checked::new(request, Release::open_search(3, 10), None).unwrap_err();
    assert_eq!(error, Error::Protected);
}
