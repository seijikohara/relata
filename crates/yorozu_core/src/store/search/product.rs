//! Recognizes the product and its version.

use hyper::{HeaderMap, StatusCode};

use super::{failure, json};
use crate::{Access, Data, Error, ServerInfo};

/// Every answer of Elasticsearch 7.14 and later has the header.
const PRODUCT_HEADER: &str = "x-elastic-product";
const ELASTICSEARCH: &str = "Elasticsearch";
const OPEN_SEARCH: &str = "OpenSearch";
/// The text in the description of Elasticsearch, also in the versions without the header.
const TAGLINE: &str = "You Know, for Search";
/// The explanation for another server.
const OTHER_PRODUCT: &str = "The server is neither Elasticsearch nor OpenSearch. Check the port. \
                             The REST API uses 9200 by default.";
/// The text for a version that the user is not allowed to see.
const UNKNOWN_VERSION: &str = "(unknown version)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Product {
    Elasticsearch,
    OpenSearch,
}

/// The first two numbers of a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u32, u32);

/// The product and the version of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Release {
    product: Product,
    /// `None` if the user is not allowed to see the version.
    version: Option<Version>,
}

impl Version {
    fn read(text: &str) -> Option<Self> {
        let mut numbers = text.split(['.', '-']).map(str::parse);
        match (numbers.next(), numbers.next()) {
            (Some(Ok(major)), Some(Ok(minor))) => Some(Self(major, minor)),
            _ => None,
        }
    }
}

impl Product {
    fn name(self) -> &'static str {
        match self {
            Self::Elasticsearch => ELASTICSEARCH,
            Self::OpenSearch => OPEN_SEARCH,
        }
    }

    /// Returns the oldest version that Yorozu supports.
    fn oldest(self) -> Version {
        match self {
            // The first version with the order of the documents in a point in time.
            Self::Elasticsearch => Version(7, 12),
            // The first version with a point in time.
            Self::OpenSearch => Version(2, 4),
        }
    }
}

impl Release {
    #[cfg(test)]
    pub fn elasticsearch(major: u32, minor: u32) -> Self {
        Self {
            product: Product::Elasticsearch,
            version: Some(Version(major, minor)),
        }
    }

    #[cfg(test)]
    pub fn open_search(major: u32, minor: u32) -> Self {
        Self {
            product: Product::OpenSearch,
            version: Some(Version(major, minor)),
        }
    }

    #[cfg(test)]
    pub fn without_version(is_elasticsearch: bool) -> Self {
        let product = match is_elasticsearch {
            true => Product::Elasticsearch,
            false => Product::OpenSearch,
        };
        Self {
            product,
            version: None,
        }
    }

    /// Returns whether the server is Elasticsearch with a version or a later one. An unknown
    /// version can be older.
    pub fn is_elasticsearch_since(self, major: u32, minor: u32) -> bool {
        let is_new = self
            .version
            .is_some_and(|version| version >= Version(major, minor));
        !self.is_open_search() && is_new
    }

    pub fn is_open_search(self) -> bool {
        self.product == Product::OpenSearch
    }

    /// Returns whether a list can continue after the last document of a point in time.
    /// OpenSearch has no unique value for the order before version 3.3.
    pub fn has_points(self) -> bool {
        !self.is_open_search() || self.version.is_none_or(|version| version >= Version(3, 3))
    }

    /// Returns whether a search has to ask for the vectors in the documents. Elasticsearch
    /// 9.2 and later leaves them out otherwise. Older versions do not know the option.
    pub fn can_ask_for_vectors(self) -> bool {
        let Some(version) = self.version else {
            return false;
        };
        let has_option = version >= Version(9, 1) || (version.0 == 8 && version.1 >= 19);
        !self.is_open_search() && has_option
    }

    /// Returns whether the request for one document has to ask for the vectors. Versions before
    /// 9.2 always return them, and do not know the parameter.
    pub fn needs_parameter_for_vectors(self) -> bool {
        self.is_elasticsearch_since(9, 2)
    }

    /// Returns whether the documents can miss their vectors without a notice.
    pub fn can_miss_vectors(self) -> bool {
        !self.is_open_search() && self.version.is_none()
    }
}

/// Reads the answer to the first request.
pub(super) fn describe(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(Release, ServerInfo), Error> {
    let answer = json::read(body).ok();
    let header = headers.get(PRODUCT_HEADER);
    let has_header = header.is_some_and(|name| name.as_bytes() == ELASTICSEARCH.as_bytes());
    if status == StatusCode::FORBIDDEN && answer.as_ref().is_some_and(failure::has_error) {
        // The user signed in, but the description needs a privilege for the cluster.
        let product = match has_header {
            true => Product::Elasticsearch,
            false => Product::OpenSearch,
        };
        return Ok(release(product, None, UNKNOWN_VERSION));
    }
    if !status.is_success() {
        let is_known = status == StatusCode::UNAUTHORIZED
            || has_header
            || answer.as_ref().is_some_and(failure::has_error);
        return Err(match is_known {
            true => failure::explain(status, body, Access::Read),
            false => Error::NotPossible(OTHER_PRODUCT.to_owned()),
        });
    }
    let other = || Error::NotPossible(OTHER_PRODUCT.to_owned());
    let answer = answer.ok_or_else(other)?;
    let number = json::text_at(&answer, &["version", "number"]).ok_or_else(other)?;
    let is_open_search = json::text_at(&answer, &["version", "distribution"])
        .is_some_and(|name| name.eq_ignore_ascii_case(OPEN_SEARCH));
    let has_tagline = json::text_at(&answer, &["tagline"]) == Some(TAGLINE);
    let product = match (is_open_search, has_header || has_tagline) {
        (true, _) => Product::OpenSearch,
        (false, true) => Product::Elasticsearch,
        (false, false) => return Err(other()),
    };
    if is_hosted(&answer) {
        // The number of the hosted product stays the same, but it has the newest functions.
        return Ok(release(product, Some(Version(u32::MAX, 0)), number));
    }
    let version = Version::read(number).ok_or_else(other)?;
    let oldest = product.oldest();
    if version < oldest {
        return Err(Error::NotPossible(format!(
            "Yorozu needs {} {}.{} or later. The version of the server is {number}.",
            product.name(),
            oldest.0,
            oldest.1
        )));
    }
    Ok(release(product, Some(version), number))
}

fn is_hosted(answer: &Data) -> bool {
    json::text_at(answer, &["version", "build_flavor"]) == Some("serverless")
}

fn release(product: Product, version: Option<Version>, number: &str) -> (Release, ServerInfo) {
    let info = ServerInfo {
        product: product.name().to_owned(),
        version: number.to_owned(),
        database: None,
    };
    (Release { product, version }, info)
}

#[cfg(test)]
mod tests {
    use hyper::header::HeaderValue;

    use super::*;

    fn describe_text(status: u16, body: &str) -> Result<(Release, ServerInfo), Error> {
        let status = StatusCode::from_u16(status).unwrap();
        describe(status, &HeaderMap::new(), body.as_bytes())
    }

    fn with_header(status: u16, body: &str) -> Result<(Release, ServerInfo), Error> {
        let mut headers = HeaderMap::new();
        headers.insert(PRODUCT_HEADER, HeaderValue::from_static(ELASTICSEARCH));
        let status = StatusCode::from_u16(status).unwrap();
        describe(status, &headers, body.as_bytes())
    }

    /// The answer in the documentation of Elasticsearch, with another version.
    fn elastic(version: &str, flavor: &str) -> String {
        format!(
            r#"{{"name": "instance-0000000000", "cluster_name": "my_test_cluster",
                "cluster_uuid": "5QaxoN0pRZuOmWSxstBBwQ", "version": {{
                "build_date": "2024-02-01T13:07:13.727175297Z",
                "minimum_wire_compatibility_version": "7.17.0",
                "build_hash": "6185ba65d27469afabc9bc951cded6c17c21e3f3", "number": "{version}",
                "lucene_version": "9.9.2", "minimum_index_compatibility_version": "7.0.0",
                "build_flavor": "{flavor}", "build_snapshot": false, "build_type": "docker" }},
                "tagline": "You Know, for Search"}}"#
        )
    }

    #[test]
    fn the_description_contains_the_product() {
        let (release, info) = describe_text(200, &elastic("8.12.1", "default")).unwrap();
        assert_eq!(release, Release::elasticsearch(8, 12));
        assert_eq!(
            (info.product.as_str(), info.version.as_str()),
            ("Elasticsearch", "8.12.1")
        );

        let body = r#"{"name": "node", "version": {"distribution": "opensearch",
            "number": "3.0.0-beta1", "build_type": "tar"},
            "tagline": "The OpenSearch Project: https://opensearch.org/"}"#;
        let (release, info) = describe_text(200, body).unwrap();
        assert_eq!(release, Release::open_search(3, 0));
        assert_eq!(info.product, "OpenSearch");
        assert_eq!(info.version, "3.0.0-beta1");
    }

    #[test]
    fn another_server_is_a_problem() {
        for (status, body) in [
            (200, r#"{"couchdb": "Welcome", "version": "3.5.0"}"#),
            (200, r#"{"version": {"number": "3.5.0"}}"#),
            (200, "<html>"),
            (404, "not found"),
        ] {
            let error = describe_text(status, body).unwrap_err().to_string();
            assert!(error.contains("neither"), "{error}");
        }
        let error = describe_text(200, &elastic("7.10.2", "oss")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Yorozu needs Elasticsearch 7.12 or later. The version of the server is 7.10.2."
        );
        let error = describe_text(401, "Unauthorized").unwrap_err();
        assert!(matches!(error, Error::Authentication(_)), "{error:?}");
        let body = r#"{"error": {"type": "cluster_block_exception", "reason": "no master"}}"#;
        let error = describe_text(503, body).unwrap_err();
        assert!(matches!(error, Error::Server(_)), "{error:?}");
    }

    #[test]
    fn a_user_without_a_privilege_for_the_cluster_can_connect() {
        let body = r#"{"error": {"type": "security_exception", "reason": "no permissions"},
            "status": 403}"#;
        let (release, info) = with_header(403, body).unwrap();
        assert_eq!(info.product, "Elasticsearch");
        assert!(release.has_points() && release.can_miss_vectors());
        let (release, info) = describe_text(403, body).unwrap();
        assert_eq!(info.product, "OpenSearch");
        assert!(release.has_points() && !release.can_miss_vectors());
        assert!(describe_text(403, "<html>").is_err());
    }

    #[test]
    fn each_version_has_its_functions() {
        assert!(!Release::open_search(3, 2).has_points());
        assert!(Release::open_search(3, 3).has_points());
        assert!(Release::elasticsearch(7, 12).has_points());
        for (release, expected) in [
            (Release::elasticsearch(8, 18), false),
            (Release::elasticsearch(8, 19), true),
            (Release::elasticsearch(9, 0), false),
            (Release::elasticsearch(9, 1), true),
            (Release::open_search(9, 1), false),
        ] {
            assert_eq!(release.can_ask_for_vectors(), expected, "{release:?}");
        }
        assert!(!Release::elasticsearch(9, 1).needs_parameter_for_vectors());
        assert!(Release::elasticsearch(9, 2).needs_parameter_for_vectors());
        assert!(!Release::open_search(9, 2).needs_parameter_for_vectors());
        let (hosted, info) = describe_text(200, &elastic("8.11.0", "serverless")).unwrap();
        assert!(hosted.can_ask_for_vectors());
        assert_eq!(info.version, "8.11.0");
    }
}
