//! The console with the server of the other tests.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use hyper::Method;

use super::{
    super::{access::rate, product::Release, request::Message},
    *,
};
use crate::{Access, Reply, connection::lock, store::Command};

/// The largest number of documents of a reply.
const LIMIT: usize = 10;
const EMPTY: &str = r#"{"took": 1, "timed_out": false, "hits": {"total": 0, "hits": []}}"#;

impl Host {
    /// Finds the only request in a text.
    fn command(&self, text: &str) -> Command {
        let mut commands = self.store.console().plan(text, 0..text.len());
        assert_eq!(commands.len(), 1, "{text}");
        commands.remove(0)
    }

    /// Runs a text. The connection gives a permission only if it accepts changes.
    fn run(&self, text: &str, control: &Control) -> Result<Vec<Reply>, Error> {
        let mut replies = Vec::new();
        let permit = self.store.permit().ok();
        let on_reply = &mut |reply| replies.push(reply);
        let console = self.store.console();
        console.run(&self.command(text), None, LIMIT, permit, control, on_reply)?;
        Ok(replies)
    }

    /// Returns the requests after the sign-in.
    fn received(&self) -> Vec<String> {
        lock(&self.log)[1..].to_vec()
    }
}

/// Returns what a request does that the server received.
fn rate_received(request: &str) -> Access {
    let mut parts = request.splitn(3, ' ');
    let method: Method = parts.next().unwrap().parse().unwrap();
    let mut message = Message::new(method, parts.next().unwrap());
    message.body = parts.next().filter(|body| !body.is_empty()).map(Into::into);
    rate(&message, Release::elasticsearch(9, 2))
}

/// The texts of the user, and the requests that the server receives for them.
const REQUESTS: [(&str, Access, &str); 16] = [
    ("GET /", Access::Read, "GET / "),
    (
        "get orders/_search // all\n{ // the query\n  \"size\": 1.0 }",
        Access::Read,
        "GET /orders/_search {  \n  \"size\": 1.0 }",
    ),
    (
        "GET /注文/_doc/a%2Fb?q=\"x\"",
        Access::Read,
        "GET /%E6%B3%A8%E6%96%87/_doc/a%2Fb?q=%22x%22 ",
    ),
    (
        "GET _cat/indices?v",
        Access::Read,
        "GET /_cat/indices?v&format=json ",
    ),
    ("HEAD /orders", Access::Read, "HEAD /orders "),
    (
        "POST /_search/scroll\n{\"scroll_id\": \"a\"}",
        Access::Read,
        "POST /_search/scroll {\"scroll_id\": \"a\"}",
    ),
    (
        "POST /orders/_pit?keep_alive=1m",
        Access::Read,
        "POST /orders/_pit?keep_alive=1m ",
    ),
    (
        "POST /_sql\n{\"query\": \"\"\"SELECT \"a\"\nFROM b\"\"\"}",
        Access::Read,
        "POST /_sql {\"query\": \"SELECT \\\"a\\\"\\nFROM b\"}",
    ),
    (
        "POST /_msearch\n{}\n// all\n{\n\"size\": 1}",
        Access::Read,
        "POST /_msearch {}\n{ \"size\": 1}\n",
    ),
    (
        "POST /_sql\n{\"query\": \"\"\"DELETE FROM b\"\"\"}",
        Access::Write,
        "POST /_sql {\"query\": \"DELETE FROM b\"}",
    ),
    (
        "POST /_sql\n{\"query\": \"SELECT 1\", \"query\": \"DELETE FROM b\"}",
        Access::Write,
        "POST /_sql {\"query\": \"SELECT 1\", \"query\": \"DELETE FROM b\"}",
    ),
    ("DELETE /orders", Access::Write, "DELETE /orders "),
    (
        "GET /orders/%5Frefresh",
        Access::Write,
        "GET /orders/%5Frefresh ",
    ),
    (
        "GET //orders//_flush",
        Access::Write,
        "GET //orders//_flush ",
    ),
    (
        "POST /orders/_delete_by_query?x=/_search",
        Access::Write,
        "POST /orders/_delete_by_query?x=/_search ",
    ),
    (
        "DELETE /_search/scroll",
        Access::Write,
        "DELETE /_search/scroll ",
    ),
];

#[test]
fn the_server_receives_the_message_of_the_check() {
    let host = Host::start(|_, _| ok("{}"));
    for (text, access, expected) in REQUESTS {
        lock(&host.log).truncate(1);
        assert_eq!(host.command(text).access, access, "{text}");
        host.run(text, &Control::default()).unwrap();
        assert_eq!(host.received(), [expected]);
        assert_eq!(rate_received(expected), access, "{text}");
    }
}

#[test]
fn a_protected_connection_sends_only_requests_that_read() {
    let host = Host::start(|_, _| ok("{}"));
    host.store.set_allows_changes(false);
    for (text, access, expected) in REQUESTS {
        lock(&host.log).truncate(1);
        let result = host.run(text, &Control::default());
        match access {
            Access::Read => {
                result.unwrap();
                assert_eq!(host.received(), [expected]);
            }
            Access::Write => {
                let error = result.unwrap_err();
                let is_statement =
                    expected.contains("\"DELETE FROM b\"}") && !text.contains("\", ");
                match is_statement {
                    true => assert!(error.to_string().contains("starts with SELECT"), "{error}"),
                    false => assert_eq!(error, Error::Protected),
                }
                assert!(host.received().is_empty(), "{text}");
            }
        }
    }
    // The fields of the command do not decide.
    let command = Command {
        access: Access::Read,
        ..host.command("DELETE /orders")
    };
    let console = host.store.console();
    let result = console.run(
        &command,
        None,
        LIMIT,
        None,
        &Control::default(),
        &mut |_| {},
    );
    assert_eq!(result, Err(Error::Protected));
    let explained = console.explain(&command, None, &Control::default());
    assert_eq!(explained, Ok(None));
    assert!(host.received().is_empty());
}

#[test]
fn a_body_with_lines_has_its_own_type() {
    let is_right = Arc::new(AtomicUsize::new(0));
    let count = is_right.clone();
    let password = Password::text("pw");
    let host = Host::start_with("elastic", password, move |line, head, _| {
        let head = head.to_ascii_lowercase();
        let expected = match line {
            "POST /_bulk" => "content-type: application/x-ndjson\r\n",
            "POST /a/_doc" => "content-type: application/json\r\n",
            _ => return ok(DESCRIPTION),
        };
        count.fetch_add(usize::from(head.contains(expected)), SeqCst);
        ok(r#"{"errors": false, "items": []}"#)
    });
    let host = host.unwrap();
    for text in ["POST /_bulk\n{\"delete\": {}}", "POST /a/_doc\n{}"] {
        host.run(text, &Control::default()).unwrap();
    }
    assert_eq!(is_right.load(SeqCst), 2);
}

#[test]
fn a_plan_does_not_run_the_search() {
    let host = Host::start(|line, _| match line {
        line if line.contains("/broken/") => Answer::Json(403, FORBIDDEN.to_owned()),
        _ => ok(r#"{"valid": true}"#),
    });
    host.store.set_allows_changes(false);
    let explain = |text: &str| {
        lock(&host.log).truncate(1);
        let command = host.command(text);
        let console = host.store.console();
        console.explain(&command, None, &Control::default())
    };
    let description = Data::parse(r#"{"valid": true}"#).unwrap();
    let start = "_validate/query?explain=true&rewrite=true";
    for (text, expected) in [
        (
            "GET /orders/_search?size=1&q=a:1&scroll=1m\n{\"size\": 2}",
            format!("POST /orders/{start}&q=a:1 "),
        ),
        (
            "POST /_count\n{\"query\": {\"match_all\": {}}, \"size\": 2}",
            format!("POST /{start} {{\"query\": {{\"match_all\": {{}}}}}}"),
        ),
    ] {
        assert_eq!(explain(text), Ok(Some(description.clone())), "{text}");
        assert_eq!(host.received(), [expected]);
    }
    for text in [
        "GET /orders",
        "DELETE /orders",
        "PUT /orders/_search",
        "POST /orders/_delete_by_query\n{\"query\": {}}",
        "GET /_search\n{\"pit\": {\"id\": \"a\"}}",
    ] {
        assert_eq!(explain(text), Ok(None), "{text}");
        assert!(host.received().is_empty(), "{text}");
    }
    let error = explain("GET /broken/_search").unwrap_err();
    assert!(matches!(error, Error::Server(_)), "{error:?}");
    assert!(matches!(explain("GET /a\n{"), Err(Error::Syntax(_))));
}

#[test]
fn an_error_has_the_position_in_the_text() {
    let host = Host::start(|_, body| {
        let start = body.find("\"match_x\"").unwrap();
        let line = body[..start].matches('\n').count() + 1;
        let column = start - body[..start].rfind('\n').map_or(0, |end| end + 1) + 1;
        let reason = format!("[{line}:{column}] unknown query [match_x]");
        let cause = format!(r#"{{"type": "parsing_exception", "reason": "{reason}"}}"#);
        let answer = format!(
            r#"{{"error": {{"root_cause": [{cause}], {}, "status": 400}}"#,
            &cause[1..]
        );
        Answer::Json(400, answer)
    });
    let text = "GET /注文/_search // é\n/* é */ {\n  \"é\": \"\"\"é\n\"\"\", \"query\": {\n    \
                /* é */ \"match_x\": {}}}";
    let error = host.run(text, &Control::default()).unwrap_err();
    let Error::Server(error) = error else {
        panic!("{error:?}");
    };
    let before = &text[..text.find("\"match_x\"").unwrap()];
    assert_eq!(error.code, "parsing_exception");
    assert_eq!(error.position, Some(before.chars().count()));
    assert_eq!(error.line, Some(4));
}

#[test]
fn only_some_requests_start_again() {
    for (text, count) in [
        ("GET /orders/_search", 2),
        ("POST /orders/_search?scroll=1m", 2),
        // The server moved to the next page.
        ("POST /_search/scroll\n{\"scroll_id\": \"a\"}", 1),
        ("GET /_search/scroll/a", 1),
        ("PUT /orders", 1),
        ("POST /_sql\n{\"cursor\": \"a\"}", 1),
    ] {
        let host = Host::start(|_, _| Answer::Close);
        let error = host.run(text, &Control::default()).unwrap_err();
        assert!(matches!(error, Error::ConnectionLost(_)), "{error:?}");
        assert_eq!(host.received().len(), count, "{text}");
    }
}

/// Cancels a request as soon as the server receives it.
fn cancel(host: &Host, text: &str) -> Result<Vec<Reply>, Error> {
    let control = Control::default();
    thread::scope(|scope| {
        let result = scope.spawn(|| host.run(text, &control));
        host.wait_for(text.lines().next().unwrap());
        control.cancel();
        result.join().unwrap()
    })
}

#[test]
fn a_canceled_search_closes_its_connection() {
    let host = Host::start(|line, _| match line {
        "GET /_tasks?group_by=none" => ok(NO_TASKS),
        "GET /orders/_search" => {
            thread::sleep(Duration::from_secs(60));
            Answer::Close
        }
        _ => ok(EMPTY),
    });
    assert_eq!(cancel(&host, "GET /orders/_search"), Err(Error::Canceled));
    assert_eq!(host.requests("/_search").len(), 1);
    assert_eq!(host.requests("/_tasks?").len(), 1);
    // The store continues.
    assert_eq!(
        host.run("GET /_search", &Control::default()).unwrap().len(),
        2
    );
}

/// The parts of a statement can have a pause between them. The list of the server then shows
/// nothing, although the statement continues.
#[test]
fn a_canceled_statement_needs_several_confirmations() {
    let sql = "POST /_sql\n{\"query\": \"SELECT 1\"}";
    for (text, tasks, looks) in [
        (sql, "", 3),
        // One task appears after two empty lists, so the count starts again.
        (sql, "001000", 6),
        ("GET /orders/_search", "", 1),
    ] {
        let tag = Mutex::new(String::new());
        let count = AtomicUsize::new(0);
        let host = Host::start_with(
            "elastic",
            Password::text("pw"),
            move |line, head, _| match line {
                "GET /" => ok(DESCRIPTION),
                "GET /_tasks?group_by=none" => {
                    let look = count.fetch_add(1, SeqCst);
                    if tasks.as_bytes().get(look) != Some(&b'1') {
                        return ok(NO_TASKS);
                    }
                    let tag = lock(&tag).clone();
                    ok(format!(
                        r#"{{"tasks": [{{"node": "n1", "id": 7, "cancellable": true, "headers":
                        {{"X-Opaque-Id": "{tag}"}}}}]}}"#
                    ))
                }
                "POST /_tasks/n1%3A7/_cancel" => ok("{}"),
                _ => {
                    let mut lines = head.lines();
                    let header = lines.find_map(|line| line.strip_prefix("x-opaque-id: "));
                    *lock(&tag) = header.unwrap().to_owned();
                    thread::sleep(Duration::from_secs(60));
                    Answer::Close
                }
            },
        );
        let host = host.unwrap();
        assert_eq!(cancel(&host, text), Err(Error::Canceled), "{text}");
        assert_eq!(host.requests("/_tasks?").len(), looks, "{text} {tasks}");
    }
}

/// Starts a server with a change that runs until its cancellation, and then has an answer.
fn host_with_change(status: u16, answer: String) -> Host {
    let is_canceled = AtomicBool::new(false);
    let tag = Mutex::new(String::new());
    Host::start_with(
        "elastic",
        Password::text("pw"),
        move |line, head, _| match line {
            "GET /" => ok(DESCRIPTION),
            "POST /orders/_update_by_query" => {
                let header = head
                    .lines()
                    .find_map(|line| line.strip_prefix("x-opaque-id: "));
                *lock(&tag) = header.unwrap().to_owned();
                while !is_canceled.load(SeqCst) {
                    thread::sleep(PAUSE);
                }
                Answer::Json(status, answer.clone())
            }
            "GET /_tasks?group_by=none" => {
                let tag = lock(&tag).clone();
                ok(format!(
                    r#"{{"tasks": [{{"node": "n1", "id": 6, "cancellable": true, "headers":
                    {{"X-Opaque-Id": "another"}}}}, {{"node": "n1", "id": 7, "cancellable": true,
                    "headers": {{"X-Opaque-Id": "{tag}"}}}}]}}"#
                ))
            }
            "POST /_tasks/n1%3A7/_cancel" => {
                is_canceled.store(true, SeqCst);
                ok("{}")
            }
            line => panic!("{line}"),
        },
    )
    .unwrap()
}

#[test]
fn a_canceled_change_tells_what_the_server_did() {
    let host_with_change = |updated: usize| {
        let answer = format!(
            r#"{{"took": 5, "total": 5000, "updated": {updated}, "deleted": 0,
            "canceled": "by user request", "failures": []}}"#
        );
        host_with_change(200, answer)
    };
    let host = host_with_change(0);
    let text = "POST /orders/_update_by_query";
    assert_eq!(cancel(&host, text), Err(Error::Canceled));
    assert_eq!(host.requests("_update_by_query").len(), 1);

    let error = cancel(&host_with_change(2_000), text).unwrap_err();
    let start = "The server stopped the request after 2,000 of 5,000 documents.";
    assert!(matches!(error, Error::Incomplete(_)), "{error:?}");
    assert!(error.to_string().starts_with(start), "{error}");
}

/// The server can stop the search inside a change first. Its answer then has no numbers.
#[test]
fn a_canceled_change_without_numbers_is_not_complete() {
    let cause = r#"{"type": "task_cancelled_exception", "reason": "by user request"}"#;
    let search = r#""type": "search_phase_execution_exception", "reason": "all shards failed""#;
    for error in [
        cause.to_owned(),
        format!(r#"{{{search}, "failed_shards": [{{"shard": 0, "reason": {cause}}}]}}"#),
        format!(r#"{{{search}, "failed_shards": [], "caused_by": {cause}}}"#),
    ] {
        for status in [400, 500] {
            let answer = format!(r#"{{"error": {error}, "status": {status}}}"#);
            let host = host_with_change(status, answer);
            assert_eq!(
                cancel(&host, "POST /orders/_update_by_query"),
                Err(Error::Incomplete("The operation was canceled.".to_owned())),
                "{error} {status}"
            );
            assert_eq!(host.requests("_update_by_query").len(), 1);
        }
    }
}

#[test]
fn a_change_that_continues_is_a_failure() {
    let host = Host::start(|line, _| match line {
        "GET /_tasks?group_by=none" => Answer::Json(403, FORBIDDEN.to_owned()),
        _ => {
            thread::sleep(Duration::from_secs(60));
            Answer::Close
        }
    });
    let error = cancel(&host, "POST /_reindex\n{}").unwrap_err();
    let is_explained = matches!(&error, Error::CancelFailed(text) if text.contains("unauthorized"));
    assert!(is_explained, "{error:?}");
}
