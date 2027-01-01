//! Signs a request with Signature Version 4 of AWS.

use aws_lc_rs::{digest, hmac};
use hyper::header::{self, HeaderName, HeaderValue};
use jiff::Timestamp;
use secrecy::{ExposeSecret as _, SecretString};

use crate::Error;

/// The name of the service in a signature.
const SERVICE: &str = "dynamodb";
const ALGORITHM: &str = "AWS4-HMAC-SHA256";
/// The last part of the scope of a signature.
const TERMINATOR: &str = "aws4_request";
/// The start of the operation in the header `X-Amz-Target`.
const API: &str = "DynamoDB_20120810";
const CONTENT_TYPE: HeaderValue = HeaderValue::from_static("application/x-amz-json-1.0");
const DATE: HeaderName = HeaderName::from_static("x-amz-date");
const TOKEN: HeaderName = HeaderName::from_static("x-amz-security-token");
const TARGET: HeaderName = HeaderName::from_static("x-amz-target");

/// An access key of AWS.
#[derive(Clone, Debug)]
pub(super) struct Credentials {
    pub id: String,
    pub secret: SecretString,
    /// The token of a key that is valid only for a short time.
    pub token: Option<SecretString>,
}

/// The place where a signature is valid.
#[derive(Clone, Copy, Debug)]
struct Scope<'a> {
    region: &'a str,
    service: &'a str,
    /// The time in the form `20261231T235959Z`.
    time: &'a str,
}

/// Creates the headers of a request for an operation: the description of the content, and the
/// signature.
pub(super) fn headers(
    credentials: &Credentials,
    region: &str,
    host: &HeaderValue,
    operation: &str,
    body: &[u8],
    time: Timestamp,
) -> Result<Vec<(HeaderName, HeaderValue)>, Error> {
    let time = time.strftime("%Y%m%dT%H%M%SZ").to_string();
    let value = |text: &str, is_secret: bool| {
        let value = HeaderValue::from_str(text).map(|mut value| {
            value.set_sensitive(is_secret);
            value
        });
        value.map_err(|_| {
            let text = "The access key or the region contains a character that is not valid. Copy \
                        the values again.";
            Error::Authentication(text.to_owned())
        })
    };
    // The names are in the order of the signature.
    let mut headers = vec![
        (header::CONTENT_TYPE, CONTENT_TYPE),
        (header::HOST, host.clone()),
        (DATE, value(&time, false)?),
    ];
    if let Some(token) = &credentials.token {
        headers.push((TOKEN, value(token.expose_secret(), true)?));
    }
    headers.push((TARGET, value(&format!("{API}.{operation}"), false)?));
    let scope = Scope {
        region,
        service: SERVICE,
        time: &time,
    };
    let signed: Vec<(&str, &[u8])> = headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_bytes()))
        .collect();
    let authorization = authorization(credentials, scope, &signed, body);
    headers.push((header::AUTHORIZATION, value(&authorization, true)?));
    // The client adds the host itself.
    headers.retain(|(name, _)| name != header::HOST);
    Ok(headers)
}

/// Writes the header `Authorization` for a request with `POST` to the path `/`. The headers
/// are in the order of their names.
fn authorization(
    credentials: &Credentials,
    scope: Scope<'_>,
    headers: &[(&str, &[u8])],
    body: &[u8],
) -> String {
    let names: Vec<&str> = headers.iter().map(|(name, _)| *name).collect();
    let names = names.join(";");
    let mut request = b"POST\n/\n\n".to_vec();
    for (name, value) in headers {
        request.extend_from_slice(name.as_bytes());
        request.push(b':');
        request.extend_from_slice(value.trim_ascii());
        request.push(b'\n');
    }
    request.extend_from_slice(format!("\n{names}\n{}", hash(body)).as_bytes());

    let Scope {
        region,
        service,
        time,
    } = scope;
    let day = time.split('T').next().unwrap_or_default();
    let scope = format!("{day}/{region}/{service}/{TERMINATOR}");
    let text = format!("{ALGORITHM}\n{time}\n{scope}\n{}", hash(&request));
    let start = format!("AWS4{}", credentials.secret.expose_secret());
    let parts = [day, region, service, TERMINATOR, &text];
    let signature = parts.into_iter().fold(start.into_bytes(), |key, part| {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &key);
        hmac::sign(&key, part.as_bytes()).as_ref().to_vec()
    });
    format!(
        "{ALGORITHM} Credential={}/{scope}, SignedHeaders={names}, Signature={}",
        credentials.id,
        hexadecimal(&signature)
    )
}

fn hash(bytes: &[u8]) -> String {
    hexadecimal(digest::digest(&digest::SHA256, bytes).as_ref())
}

/// Writes two digits for each byte.
pub(super) fn hexadecimal(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The public example of the documentation and of the test suite of AWS.
    fn example(token: Option<&str>) -> Credentials {
        Credentials {
            id: "AKIDEXAMPLE".to_owned(),
            secret: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            token: token.map(Into::into),
        }
    }

    const SCOPE: Scope<'_> = Scope {
        region: "us-east-1",
        service: "service",
        time: "20150830T123600Z",
    };

    #[test]
    fn a_signature_has_the_value_of_the_test_suite_of_aws() {
        // The case `post-vanilla`.
        let headers: [(&str, &[u8]); 2] = [
            ("host", b"example.amazonaws.com"),
            ("x-amz-date", b"20150830T123600Z"),
        ];
        assert_eq!(
            authorization(&example(None), SCOPE, &headers, b""),
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, \
             Signature=5da7c1a2acd57cee7505fc6676e4e544621c30862966e37dddb68e92efbe5d6b"
        );
    }

    #[test]
    fn a_token_is_a_part_of_the_signature() {
        // The case `post-sts-header-before`.
        let token = "AQoDYXdzEPT//////////wEXAMPLEtc764bNrC9SAPBSM22wDOk4x4HIZ8j4FZTwdQWLWsKWHGBuF\
                     qwAeMicRXmxfpSPfIeoIYRqTflfKD8YUuwthAx7mSEI/qkPpKPi/kMcGdQrmGdeehM4IC1NtBmUpp\
                     2wUE8phUZampKsburEDy0KPkyQDYwT7WZ0wq5VSXDvp75YU9HFvlRd8Tx6q6fE8YQcHNVXAkiY9q6\
                     d+xo0rKwT38xVqr7ZD0u0iPPkUL64lIZbqBAz+scqKmlzm8FDrypNC9Yjc8fPOLn9FX9KSYvKTr4r\
                     vx3iSIlTJabIQwj2ICCR/oLxBA==";
        let headers = [
            ("host", b"example.amazonaws.com".as_slice()),
            ("x-amz-date", b"20150830T123600Z"),
            ("x-amz-security-token", token.as_bytes()),
        ];
        let authorization = authorization(&example(Some(token)), SCOPE, &headers, b"");
        let signature = "85d96828115b5dc0cfc3bd16ad9e210dd772bbebba041836c64533a82be05ead";
        assert!(authorization.ends_with(signature), "{authorization}");
    }

    #[test]
    fn a_request_has_the_headers_of_the_api() {
        let host = HeaderValue::from_static("dynamodb.us-east-1.amazonaws.com");
        let time: Timestamp = "2026-12-31T23:59:58.7Z".parse().unwrap();
        let credentials = example(Some("the-token"));
        let create =
            |credentials| headers(credentials, "us-east-1", &host, "ListTables", b"{}", time);
        let headers = create(&credentials).unwrap();
        let text = |name: &str| {
            let (_, value) = headers.iter().find(|(known, _)| known == name).unwrap();
            value.to_str().unwrap()
        };
        assert_eq!(text("x-amz-date"), "20261231T235958Z");
        assert_eq!(text("x-amz-target"), "DynamoDB_20120810.ListTables");
        assert_eq!(text("content-type"), "application/x-amz-json-1.0");
        assert!(text("authorization").contains(
            "AKIDEXAMPLE/20261231/us-east-1/dynamodb/aws4_request, SignedHeaders=content-type;\
             host;x-amz-date;x-amz-security-token;x-amz-target, "
        ));
        assert!(headers.iter().all(|(name, _)| name != "host"));
        let debug = format!("{headers:?} {credentials:?}");
        assert!(!debug.contains("the-token"), "{debug}");
        assert!(!debug.contains("Signature="), "{debug}");
        assert!(!debug.contains("wJalr"), "{debug}");
        let error = create(&example(Some("a\nb"))).unwrap_err();
        assert!(!error.to_string().contains("a\nb"), "{error}");
    }
}
