//! Translates the text of a request into the message for the server.

use std::ops::Range;

use hyper::Method;
use serde::de::IgnoredAny;

use super::{
    super::{
        access::{decode, forms, has_folder, split, wrong_code},
        request::Message,
    },
    scan::{Kind, Request, Token, requests},
};
use crate::{Data, SyntaxProblem};

/// The operations with one JSON value in each line of the body.
const LINES: [&str; 4] = ["_bulk", "_bulk/stream", "_msearch", "_msearch/template"];
/// The start of the paths that return a table.
const TABLES: &str = "/_cat/";
/// The parameters that select another form of a table.
const TABLE_FORMS: [&str; 2] = ["format", "help"];

/// A request that the server can receive.
#[derive(Debug)]
pub(super) struct Parsed {
    pub message: Message,
    map: Map,
}

/// Connects the positions in a body with the positions in the text of the user.
#[derive(Debug, Default)]
struct Map(Vec<Part>);

#[derive(Debug)]
struct Part {
    body: Range<usize>,
    source: Range<usize>,
}

impl Map {
    /// Returns the position in the text of the user.
    fn source(&self, position: usize) -> Option<usize> {
        let index = self.0.partition_point(|part| part.body.start <= position);
        let part = self.0.get(index.checked_sub(1)?)?;
        let distance = position - part.body.start;
        Some(match part.body.len() == part.source.len() {
            true => part.source.start + distance.min(part.source.len()),
            // The server receives a long text in another form.
            false => part.source.start,
        })
    }
}

impl Parsed {
    /// Returns the position in the text of the user for a line and a column of the body. Both
    /// numbers start at 1, and a column is a byte.
    pub fn position(&self, line: usize, column: usize) -> Option<usize> {
        let body = self.message.body.as_deref()?;
        if self.message.is_lines {
            return None;
        }
        self.map.source(offset(body, line, column))
    }
}

/// Returns the position in bytes for a line and a column that start at 1.
fn offset(text: &str, line: usize, column: usize) -> usize {
    let mut lines = text.split_inclusive('\n');
    let skipped = lines.by_ref().take(line.saturating_sub(1));
    let start: usize = skipped.map(str::len).sum();
    let length = lines.next().unwrap_or_default().trim_end().len();
    start + column.saturating_sub(1).min(length)
}

/// Reads the text of one request.
pub(super) fn parse(text: &str) -> Result<Parsed, SyntaxProblem> {
    let mut requests = requests(text).into_iter();
    let request = match (requests.next(), requests.next()) {
        (Some(request), None) => request,
        (Some(_), Some(second)) => {
            return Err(problem("Another request starts here", second.method));
        }
        (None, _) => {
            return Err(problem(
                "A request starts with a method and a path, such as GET /_search",
                0..text.len(),
            ));
        }
    };
    let method = text[request.method.clone()].to_ascii_uppercase();
    let method = Method::from_bytes(method.as_bytes())
        .map_err(|_| problem("The method is not valid", request.method.clone()))?;
    let path = path(text, &request)?;
    let is_lines = {
        let (path, _) = split(&path);
        let path = path.trim_end_matches('/');
        LINES.iter().any(|operation| {
            let before = path.strip_suffix(operation);
            before.is_some_and(|before| before.ends_with('/'))
        })
    };
    let (body, map) = body(text, &request.body, is_lines)?;
    Ok(Parsed {
        message: Message {
            is_lines: is_lines && body.is_some(),
            body,
            ..Message::new(method, path)
        },
        map,
    })
}

fn problem(message: &str, range: Range<usize>) -> SyntaxProblem {
    SyntaxProblem {
        message: message.to_owned(),
        range,
    }
}

/// Writes the path for the server. The protection examines the result, so no other code
/// changes it afterwards.
fn path(text: &str, request: &Request) -> Result<String, SyntaxProblem> {
    let start = request.path.start;
    let source = &text[request.path.clone()];
    if source.is_empty() {
        return Err(problem(
            "The path is missing after the method",
            request.method.clone(),
        ));
    }
    let (name, _) = split(source);
    if name.contains("://") {
        return Err(problem(
            "Write only the path. The connection has the address of the server",
            request.path.clone(),
        ));
    }
    let wrong_code = wrong_code(source);
    let wrong = source.char_indices().find(|(position, character)| {
        matches!(character, '#' | '\\') || character.is_control() || Some(*position) == wrong_code
    });
    if let Some((position, character)) = wrong {
        let mut code = String::new();
        encode(&mut code, character);
        return Err(SyntaxProblem {
            message: format!("Write {code} for the character in the path"),
            range: start + position..start + position + character.len_utf8(),
        });
    }
    // A server between Yorozu and the database could follow the names of folders to a path
    // that the protection does not see.
    if forms(name).is_none_or(|forms| forms.iter().any(|form| has_folder(form))) {
        return Err(problem(
            "The path contains a part . or .., or the code %2E, so another server could change \
             the path",
            start..start + name.len(),
        ));
    }
    let mut path = String::with_capacity(source.len() + 1);
    if !source.starts_with('/') {
        path.push('/');
    }
    for character in source.chars() {
        // These signs have a meaning in an address, or they need no code.
        match character.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?%[]".contains(character) {
            true => path.push(character),
            false => encode(&mut path, character),
        }
    }
    let (name, parameters) = split(&path);
    let is_table = name.len() > TABLES.len() && name.starts_with(TABLES);
    let has_form = parameters.split('&').any(|parameter| {
        let name = decode(parameter.split('=').next().unwrap_or_default());
        TABLE_FORMS.contains(&name.as_ref())
    });
    if is_table && !has_form {
        path.push_str(match (path.contains('?'), parameters) {
            (false, _) => "?format=json",
            (true, "") => "format=json",
            (true, _) => "&format=json",
        });
    }
    Ok(path)
}

fn encode(path: &mut String, character: char) {
    for byte in character.encode_utf8(&mut [0; 4]).bytes() {
        path.push_str(&format!("%{byte:02X}"));
    }
}

/// Writes the body for the server: without comments, and with JSON for the long texts.
fn body(
    text: &str,
    tokens: &[Token],
    is_lines: bool,
) -> Result<(Option<String>, Map), SyntaxProblem> {
    let mut body = String::new();
    let mut map = Map::default();
    let mut values: Vec<Range<usize>> = Vec::new();
    let mut depth = 0_usize;
    let mut end: Option<usize> = None;
    for token in tokens {
        if !token.is_closed {
            let (message, length) = match token.kind {
                Kind::Comment => ("The comment has no end", 2),
                Kind::LongText => ("The text has no \"\"\" at its end", 3),
                _ => ("The text has no quotation mark at its end", 1),
            };
            let start = token.range.start;
            return Err(problem(message, start..start + length));
        }
        if values.is_empty() && token.kind == Kind::Comment {
            continue;
        }
        if let Some(end) = end {
            // The line breaks stay, so the server counts the same lines in most bodies.
            push(
                &mut body,
                &mut map,
                &text[end..token.range.start],
                end..token.range.start,
            );
        }
        end = Some(token.range.end);
        if token.kind == Kind::Comment {
            // A comment can separate two numbers.
            push(&mut body, &mut map, " ", token.range.clone());
            continue;
        }
        let start = body.len();
        if depth == 0 {
            if !matches!(token.kind, Kind::Sign('{' | '[')) {
                return Err(problem(
                    match values.is_empty() {
                        true => "The body starts with { or [. Write %20 for a space in the path",
                        false => "The body must end here",
                    },
                    token.range.clone(),
                ));
            }
            if !values.is_empty() && !is_lines {
                return Err(problem("The body must end here", token.range.clone()));
            }
            values.push(start..start);
        }
        match token.kind {
            Kind::LongText => {
                let json = Data::text(token.content(text)).to_text();
                push(&mut body, &mut map, &json, token.range.clone());
            }
            _ => push(
                &mut body,
                &mut map,
                &text[token.range.clone()],
                token.range.clone(),
            ),
        }
        match token.kind {
            Kind::Sign('{' | '[') => depth += 1,
            Kind::Sign('}' | ']') => depth -= 1,
            _ => {}
        }
        if let Some(value) = values.last_mut() {
            value.end = body.len();
        }
    }
    for value in &values {
        check(&body[value.clone()]).map_err(|problem| {
            let source = |position: usize| map.source(value.start + position).unwrap_or_default();
            let start = source(problem.range.start);
            SyntaxProblem {
                range: start..source(problem.range.end).max(start),
                ..problem
            }
        })?;
    }
    if values.is_empty() {
        return Ok((None, Map::default()));
    }
    if is_lines {
        // Only the space between two parts of a valid value contains line breaks.
        let lines = values.into_iter();
        let lines = lines.map(|value| body[value].replace(['\n', '\r'], " ") + "\n");
        return Ok((Some(lines.collect()), Map::default()));
    }
    Ok((Some(body), map))
}

/// Adds a part to the body.
fn push(body: &mut String, map: &mut Map, part: &str, source: Range<usize>) {
    if part.is_empty() {
        return;
    }
    let range = body.len()..body.len() + part.len();
    body.push_str(part);
    // One entry is enough for neighbors with the same text.
    if let Some(last) = map.0.last_mut()
        && last.body.len() == last.source.len()
        && range.len() == source.len()
        && last.source.end == source.start
    {
        last.body.end = range.end;
        last.source.end = source.end;
        return;
    }
    map.0.push(Part {
        body: range,
        source,
    });
}

/// Checks that a text is strict JSON.
fn check(text: &str) -> Result<(), SyntaxProblem> {
    let Err(error) = serde_json::from_str::<IgnoredAny>(text) else {
        return Ok(());
    };
    // The parser of the app explains most problems in its own words. It also accepts texts
    // that are not JSON.
    Data::parse(text)?;
    let start = offset(text, error.line(), error.column());
    let length = text[start..].chars().next().map_or(0, char::len_utf8);
    Err(problem(
        "The body is not JSON. JSON needs double quotation marks around each name and each text, \
         and it has no comma at the end of a list",
        start..start + length,
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        super::super::{access::rate, product::Release},
        *,
    };
    use crate::Access;

    fn message(text: &str) -> Message {
        parse(text)
            .unwrap_or_else(|problem| panic!("{text}: {problem:?}"))
            .message
    }

    #[test]
    fn a_request_becomes_a_message() {
        let text =
            "get orders/_search // all\n# a\n{ /* b */ \"query\": {\n  \"match\": 1.0}} // c";
        let message = message(text);
        assert_eq!(
            (message.method, message.path.as_str()),
            (Method::GET, "/orders/_search")
        );
        assert_eq!(
            message.body.unwrap(),
            "{   \"query\": {\n  \"match\": 1.0}}"
        );
        assert!(!message.is_lines);
        assert_eq!(super::parse("GET /a\n// b").unwrap().message.body, None);
    }

    #[test]
    fn a_path_keeps_its_codes() {
        for (path, expected) in [
            ("/", "/"),
            ("_search", "/_search"),
            (
                "/注文/_doc/a%2Fb?q=\"x\"",
                "/%E6%B3%A8%E6%96%87/_doc/a%2Fb?q=%22x%22",
            ),
            ("/<a-{now%2Fd}>", "/%3Ca-%7Bnow%2Fd%7D%3E"),
            ("/a?q=http://b/../c", "/a?q=http://b/../c"),
            ("//a//", "//a//"),
            ("/_cat/indices", "/_cat/indices?format=json"),
            ("/_cat/indices?", "/_cat/indices?format=json"),
            (
                "/_cat/indices?v&h=index",
                "/_cat/indices?v&h=index&format=json",
            ),
            ("/_cat/indices?format=text", "/_cat/indices?format=text"),
            ("/_cat/indices?help", "/_cat/indices?help"),
            ("/_cat", "/_cat"),
        ] {
            assert_eq!(message(&format!("GET {path}")).path, expected, "{path}");
        }
    }

    #[test]
    fn a_wrong_request_has_a_position() {
        for (text, part) in [
            ("GET", "GET"),
            ("GET /a#b", "#"),
            ("GET /a\\b", "\\"),
            ("GET /a%2", "%"),
            ("GET /a?b=100%", "%"),
            ("GET http://a/b", "http://a/b"),
            ("GET /a/../b?c", "/a/../b"),
            ("GET /a/%2e%2E/b", "/a/%2e%2E/b"),
            ("GET /a/%252e/b", "/a/%252e/b"),
            ("GET /a%2F..%2Fb", "/a%2F..%2Fb"),
            ("GET /./b", "/./b"),
            ("GET /a b", "b"),
            ("GET /a\n{} {}", "{"),
            ("GET /a\n{\"b\": 1,}", "}"),
            ("GET /a\n{\"b\" 1}", "1"),
            ("GET /a\n{\"b\": 'c'}", "'"),
            ("GET /a\n{\"b\": \"c}", "\""),
            ("GET /a\n{\"b\": \"\"\"c}", "\"\"\""),
            ("GET /a\n{ /* }", "/*"),
            ("GET /a\n{\"b\": {}", ""),
            ("POST /_bulk\n{\"index\": {}}\n{\"é\": x}", "x"),
        ] {
            let problem = parse(text).unwrap_err();
            assert_eq!(&text[problem.range], part, "{text}: {}", problem.message);
        }
        assert!(parse("GET /a\nGET /b").is_err());
        assert!(parse("{}").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn a_long_text_becomes_json() {
        let text = "POST /_sql\n{\"query\": \"\"\"\nSELECT \"a\\b\"\n\"\"\", \"x\": 1}";
        let parsed = parse(text).unwrap();
        let body = parsed.message.body.clone().unwrap();
        assert_eq!(body, r#"{"query": "\nSELECT \"a\\b\"\n", "x": 1}"#);
        let release = Release::elasticsearch(9, 2);
        assert_eq!(rate(&parsed.message, release), Access::Read);
        // The positions behind the text fit again.
        let column = body.find("1}").unwrap() + 1;
        assert_eq!(parsed.position(1, column), text.find("1}"));
        assert_eq!(parsed.position(1, 14), text.find("\"\"\""));
    }

    #[test]
    fn a_body_with_lines_has_one_value_in_each_line() {
        let text = "POST /orders/_bulk?refresh\n{\"index\": {}}\n// a\n{\n  \"a\": 1,\r\n  \
                    \"b\": \"\"\"c\nd\"\"\"\n}\n{\"delete\": {\"_id\": \"1\"}}";
        let message = message(text);
        assert!(message.is_lines);
        let body = message.body.unwrap();
        let lines: Vec<&str> = body.split('\n').collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "{\"index\": {}}");
        assert_eq!(
            Data::parse(lines[1]).unwrap().to_text(),
            r#"{"a": 1, "b": "c\nd"}"#
        );
        assert_eq!(lines[2..], ["{\"delete\": {\"_id\": \"1\"}}", ""]);
        for path in ["_msearch", "/a/_msearch/template", "/_bulk/"] {
            assert!(
                super::parse(&format!("GET {path}\n{{}}\n{{}}"))
                    .unwrap()
                    .message
                    .is_lines
            );
        }
        assert!(super::parse("GET /_my_bulk\n{}\n{}").is_err());
        assert!(!super::parse("POST /_bulk").unwrap().message.is_lines);
    }

    #[test]
    fn a_position_of_the_server_becomes_one_in_the_text() {
        let text = "GET /a // é\n{ /* é */ \"query\": {\n    \"é\": \"x\", \"match_x\": {}}}";
        let parsed = parse(text).unwrap();
        let body = parsed.message.body.clone().unwrap();
        for part in ["\"query\"", "\"match_x\""] {
            let start = body.find(part).unwrap();
            let line = body[..start].matches('\n').count() + 1;
            let column = start - body[..start].rfind('\n').map_or(0, |end| end + 1) + 1;
            assert_eq!(parsed.position(line, column), text.find(part), "{part}");
        }
        assert!(
            parsed
                .position(99, 99)
                .is_some_and(|position| position <= text.len())
        );
        assert_eq!(super::parse("GET /a").unwrap().position(1, 1), None);
    }
}
