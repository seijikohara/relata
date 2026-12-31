//! Finds the requests in a text, and the parts of their bodies.

use std::ops::Range;

/// The methods that start a request.
pub(super) const METHODS: [&str; 6] = ["GET", "POST", "PUT", "DELETE", "HEAD", "PATCH"];
/// The sign around a text that contains line breaks and quotation marks.
pub(super) const LONG_QUOTE: &str = "\"\"\"";

/// The kind of a [`Token`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A text between quotation marks.
    Text,
    /// A text between three quotation marks.
    LongText,
    Comment,
    /// Another character.
    Sign(char),
}

/// A part of a body. Spaces are no parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Token {
    pub kind: Kind,
    /// The position in bytes.
    pub range: Range<usize>,
    /// Whether the end of the text or of the comment is there.
    pub is_closed: bool,
}

/// The parts of a request. The positions are in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub method: Range<usize>,
    /// The path as the user wrote it. The range is empty without a path.
    pub path: Range<usize>,
    /// The parts of the body with the comments. The complete comments after the body are
    /// missing.
    pub body: Vec<Token>,
}

impl Token {
    /// Returns the characters between the quotation marks.
    pub fn content<'a>(&self, text: &'a str) -> &'a str {
        let quote = match self.kind {
            Kind::Text => 1,
            Kind::LongText => LONG_QUOTE.len(),
            Kind::Comment | Kind::Sign(_) => 0,
        };
        let end = if self.is_closed { quote } else { 0 };
        &text[self.range.start + quote..self.range.end - end]
    }

    pub fn is_sign(&self, sign: char) -> bool {
        self.kind == Kind::Sign(sign)
    }
}

impl Request {
    pub fn range(&self) -> Range<usize> {
        let end = self
            .body
            .last()
            .map_or(self.path.end, |last| last.range.end);
        self.method.start..end
    }
}

/// Finds all requests. A line with a method starts a request, except in a long text and in a
/// comment.
pub(super) fn requests(text: &str) -> Vec<Request> {
    let mut requests: Vec<Request> = Vec::new();
    let mut position = 0;
    let mut is_line_start = true;
    while position < text.len() {
        let Some(first) = text[position..].chars().next() else {
            break;
        };
        if first.is_whitespace() {
            is_line_start = first == '\n' || (is_line_start && first != '\r');
            position += first.len_utf8();
            continue;
        }
        let request = is_line_start.then(|| request_at(text, position)).flatten();
        is_line_start = false;
        if let Some(request) = request {
            position = request.path.end;
            requests.push(request);
            continue;
        }
        let token = token_at(text, position, first);
        position = token.range.end;
        if let Some(request) = requests.last_mut() {
            request.body.push(token);
        }
    }
    for request in &mut requests {
        while request
            .body
            .pop_if(|last| last.kind == Kind::Comment && last.is_closed)
            .is_some()
        {}
    }
    requests
}

/// Reads the method and the path at the start of a line.
fn request_at(text: &str, start: usize) -> Option<Request> {
    let is_space = |character: char| character.is_whitespace() && character != '\n';
    let line = text[start..].split('\n').next().unwrap_or_default();
    let length = line.find(char::is_whitespace).unwrap_or(line.len());
    let method = &line[..length];
    if !METHODS.iter().any(|name| name.eq_ignore_ascii_case(method)) {
        return None;
    }
    let rest = &line[length..];
    let space = rest.find(|character| !is_space(character));
    let path_start = start + length + space.unwrap_or(0);
    let path = space.map_or("", |space| &rest[space..]);
    let path_length = match path.starts_with('#') {
        true => 0,
        false => path.find(char::is_whitespace).unwrap_or(path.len()),
    };
    Some(Request {
        method: start..start + length,
        path: path_start..path_start + path_length,
        body: Vec::new(),
    })
}

/// Reads the next part of a text without requests.
pub(super) fn token_after(text: &str, position: usize) -> Option<Token> {
    let rest = text[position..].trim_start();
    let first = rest.chars().next()?;
    Some(token_at(text, text.len() - rest.len(), first))
}

fn token_at(text: &str, start: usize, first: char) -> Token {
    let rest = &text[start..];
    let (kind, end) = if let Some(content) = rest.strip_prefix(LONG_QUOTE) {
        let end = content.find(LONG_QUOTE).map(|end| {
            let end = LONG_QUOTE.len() * 2 + end;
            // The text itself can end with quotation marks.
            let after = &rest[end..];
            end + after.len() - after.trim_start_matches('"').len()
        });
        (Kind::LongText, end)
    } else if first == '"' {
        (Kind::Text, text_end(rest, first))
    } else if first == '#' || rest.starts_with("//") {
        let end = rest.find('\n').unwrap_or(rest.len());
        (Kind::Comment, Some(end))
    } else if let Some(comment) = rest.strip_prefix("/*") {
        let end = comment.find("*/").map(|end| end + "/**/".len());
        (Kind::Comment, end)
    } else {
        (Kind::Sign(first), Some(first.len_utf8()))
    };
    let length = end.unwrap_or_else(|| match kind {
        // JSON has no line break in a text, so the next line starts again.
        Kind::Text => rest.find('\n').unwrap_or(rest.len()),
        _ => rest.len(),
    });
    Token {
        kind,
        range: start..start + length,
        is_closed: end.is_some(),
    }
}

/// Returns the end of a text on the same line. The text starts with its quotation mark.
pub(super) fn text_end(rest: &str, quote: char) -> Option<usize> {
    let mut is_escaped = false;
    for (index, character) in rest.char_indices().skip(1) {
        match character {
            '\n' => return None,
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            _ if character == quote => return Some(index + quote.len_utf8()),
            _ => {}
        }
    }
    None
}

/// Finds the requests for a selection. An empty selection gives the request with the cursor
/// in one of its lines.
pub(super) fn selected(text: &str, selection: Range<usize>) -> Vec<Range<usize>> {
    if !selection.is_empty() {
        let part = text.get(selection.clone()).unwrap_or_default();
        let ranges = requests(part).into_iter().map(|request| request.range());
        return ranges
            .map(|range| range.start + selection.start..range.end + selection.start)
            .collect();
    }
    let cursor = text.floor_char_boundary(selection.start);
    let ranges = requests(text).into_iter().map(|request| request.range());
    let mut ranges = ranges.filter(|range| {
        let start = text[..range.start].rfind('\n').map_or(0, |end| end + 1);
        let end = text[range.end..].find('\n');
        let end = end.map_or(text.len(), |end| end + range.end);
        (start..=end).contains(&cursor)
    });
    ranges.next().into_iter().collect()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn tokens(text: &str) -> Vec<Token> {
        let first = token_after(text, 0);
        std::iter::successors(first, |token| token_after(text, token.range.end)).collect()
    }

    fn texts(text: &str) -> Vec<&str> {
        let requests = requests(text).into_iter();
        requests.map(|request| &text[request.range()]).collect()
    }

    #[test]
    fn a_line_with_a_method_starts_a_request() {
        let text = "# first\n  GET /orders/_search // all\n{\n  \"query\": {}\n}\n# end\n\n\
                    post orders/_doc\n{\"a\": \"\"\"\nDELETE /orders\n\"\"\"}\n\
                    /*\nDELETE /a\n*/\nGET\nGET /last";
        assert_eq!(
            texts(text),
            [
                "GET /orders/_search // all\n{\n  \"query\": {}\n}",
                "post orders/_doc\n{\"a\": \"\"\"\nDELETE /orders\n\"\"\"}",
                "GET",
                "GET /last",
            ]
        );
        assert!(texts("{\"a\": 1}\nGETS /x\n\"\nGETTER").is_empty());
        // A text without an end stops at the end of its line.
        assert_eq!(
            texts("PUT /a\n{\"b: 1}\nGET /c"),
            ["PUT /a\n{\"b: 1}", "GET /c"]
        );
        assert_eq!(
            texts("GET /a\r\n{}\r\nGET /b\r\n"),
            ["GET /a\r\n{}", "GET /b"]
        );
        assert_eq!(texts("GET /*/_x\nGET # a"), ["GET /*/_x", "GET "]);
    }

    #[test]
    fn a_text_has_its_content() {
        let text = r#""a\"b" """c "d"""" "e"#;
        let contents: Vec<_> = tokens(text)
            .iter()
            .map(|token| (token.content(text), token.is_closed))
            .collect();
        assert_eq!(
            contents,
            [("a\\\"b", true), ("c \"d\"", true), ("e", false)]
        );
        let text = "\"\"\"a\nb // \"c\" /* d";
        assert_eq!(tokens(text).len(), 1);
        assert!(!tokens("1 /* d")[1].is_closed);
    }

    #[test]
    fn a_long_text_does_not_need_much_time() {
        for part in [
            " ",
            "\n",
            "\"",
            "/*",
            "\"\"\"",
            "GET /a\n",
            "GET /a\n{\"a\": 1}\n",
            "{\"a\": 1}, ",
        ] {
            let text = part.repeat((1 << 20) / part.len());
            let start = Instant::now();
            selected(&text, 0..0);
            selected(&text, 0..text.len());
            // The tests run without optimizations.
            let time = start.elapsed();
            assert!(time < Duration::from_secs(4), "{part}: {time:?}");
        }
    }

    #[test]
    fn the_cursor_selects_a_request() {
        let text = "GET /a // x\n{\n}  \n\nGET /b\n";
        let at = |cursor: usize| {
            selected(text, cursor..cursor)
                .pop()
                .map(|range| &text[range])
        };
        assert_eq!(at(0), Some("GET /a // x\n{\n}"));
        for part in ["// x", "{", "}  "] {
            assert_eq!(at(text.find(part).unwrap()), at(0), "{part}");
        }
        assert_eq!(at(text.find("  \n").unwrap() + 2), at(0));
        assert_eq!(at(text.find("\n\nGET").unwrap() + 1), None);
        assert_eq!(at(text.len() - 1), Some("GET /b"));
        assert_eq!(at(text.len()), None);
        assert_eq!(at(1000), None);
        let mut last = selected(text, 1..text.len());
        assert_eq!(last.len(), 1);
        assert_eq!(last.pop().map(|range| &text[range]), Some("GET /b"));
        assert_eq!(selected(text, 0..text.len()).len(), 2);
    }
}
