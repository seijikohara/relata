//! Reads the region and the access key from the settings of a connection.

use jiff::Timestamp;
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;

use super::sign::Credentials;
use crate::{Error, Server};

/// The end of the host names of AWS in most regions.
const DOMAIN: &str = ".amazonaws.com";
/// The end of the host names of AWS in China.
const CHINA_DOMAIN: &str = ".amazonaws.com.cn";
/// The start of the names of the regions in China.
const CHINA_PREFIX: &str = "cn-";
/// The end of the host names in the European Sovereign Cloud of AWS.
const SOVEREIGN_DOMAIN: &str = ".amazonaws.eu";
/// The start of the names of the regions in the European Sovereign Cloud.
const SOVEREIGN_PREFIX: &str = "eusc-";
/// The ends of the host names of AWS.
const DOMAINS: [&str; 6] = [
    DOMAIN,
    CHINA_DOMAIN,
    SOVEREIGN_DOMAIN,
    ".api.aws",
    ".api.amazonwebservices.com.cn",
    ".api.amazonwebservices.eu",
];
/// The parts of a host name before the region.
const SERVICES: [&str; 3] = ["dynamodb", "dynamodb-fips", "ddb"];
/// The part of a host name for the change records of the tables. The host has no tables.
const STREAMS: &str = "streams";

/// The output of a command for AWS, such as `aws configure export-credentials`.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessOutput {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
    expiration: Option<String>,
}

/// Returns the region of the settings, or the region in the name of the host.
pub(super) fn region(server: &Server) -> Result<String, Error> {
    let region = server.database.as_deref().map(str::trim);
    if let Some(region) = region.filter(|region| !region.is_empty()) {
        return Ok(region.to_owned());
    }
    region_of_host(&server.host)
        .map(str::to_owned)
        .ok_or_else(|| {
            let text = "The name of the host does not contain a region. Enter the region, for \
                        example us-east-1.";
            Error::NotPossible(text.to_owned())
        })
}

/// Returns the host of DynamoDB in a region.
pub fn host_of_region(region: &str) -> String {
    let domain = if region.starts_with(CHINA_PREFIX) {
        CHINA_DOMAIN
    } else if region.starts_with(SOVEREIGN_PREFIX) {
        SOVEREIGN_DOMAIN
    } else {
        DOMAIN
    };
    format!("{}.{region}{domain}", SERVICES[0])
}

/// Returns the region in the name of a host of DynamoDB. Returns `None` for another host.
pub fn region_of_host(host: &str) -> Option<&str> {
    let host = host.trim_end_matches('.');
    DOMAINS.iter().find(|domain| host.ends_with(*domain))?;
    if host.split('.').any(|label| label == STREAMS) {
        return None;
    }
    let mut labels = host.split('.');
    labels.find(|label| SERVICES.contains(label))?;
    // Every region has the form `ap-northeast-1`.
    labels
        .next()
        .filter(|label| label.contains('-') && label.ends_with(|end: char| end.is_ascii_digit()))
}

/// Reads the access key. The password is the secret part of the key, or the JSON of a command
/// for AWS with a complete key.
pub(super) fn credentials(
    user: &str,
    password: Option<&SecretString>,
    now: Timestamp,
) -> Result<Credentials, Error> {
    let failed = |text: &str| Err(Error::Authentication(text.to_owned()));
    let password = password.map(|password| password.expose_secret().trim());
    let Some(password) = password.filter(|password| !password.is_empty()) else {
        return failed("Enter the access key ID and the secret access key.");
    };
    if !password.starts_with('{') {
        if user.is_empty() {
            return failed("Enter the access key ID.");
        }
        return Ok(Credentials {
            id: user.to_owned(),
            secret: password.into(),
            token: None,
        });
    }
    // The explanation of the parser can contain a part of the secret key.
    let Ok(output) = serde_json::from_str::<ProcessOutput>(password) else {
        return failed(
            "The JSON for the secret access key does not contain AccessKeyId and \
             SecretAccessKey. Use the output of aws configure export-credentials.",
        );
    };
    let end = output.expiration.as_deref();
    let end = end.and_then(|end| end.parse::<Timestamp>().ok());
    if let Some(end) = end.filter(|end| *end <= now) {
        return failed(&format!(
            "The temporary access key ended at {end}. Sign in to AWS again."
        ));
    }
    let token = output.session_token.filter(|token| !token.is_empty());
    Ok(Credentials {
        id: output.access_key_id,
        secret: output.secret_access_key.into(),
        token: token.map(Into::into),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tls;

    #[test]
    fn the_host_contains_the_region() {
        for (host, expected) in [
            (
                "dynamodb.ap-northeast-1.amazonaws.com",
                Some("ap-northeast-1"),
            ),
            (
                "dynamodb-fips.us-gov-west-1.amazonaws.com",
                Some("us-gov-west-1"),
            ),
            ("dynamodb.eu-west-1.api.aws", Some("eu-west-1")),
            ("dynamodb.cn-north-1.amazonaws.com.cn", Some("cn-north-1")),
            (
                "dynamodb.eusc-de-east-1.amazonaws.eu",
                Some("eusc-de-east-1"),
            ),
            (
                "dynamodb.eusc-de-east-1.api.amazonwebservices.eu",
                Some("eusc-de-east-1"),
            ),
            (
                "123456789012.ddb.us-east-2.amazonaws.com",
                Some("us-east-2"),
            ),
            (
                "vpce-0a1b-2c3d.dynamodb.us-east-1.vpce.amazonaws.com",
                Some("us-east-1"),
            ),
            ("streams.dynamodb.us-east-1.amazonaws.com", None),
            ("streams.dynamodb.us-east-1.api.aws", None),
            ("dynamodb.amazonaws.com", None),
            ("dynamodb.us-east-1.example.com", None),
            ("localhost", None),
            ("127.0.0.1", None),
        ] {
            assert_eq!(region_of_host(host), expected, "{host}");
        }
    }

    #[test]
    fn a_region_has_a_host() {
        for (region, host) in [
            ("ap-northeast-1", "dynamodb.ap-northeast-1.amazonaws.com"),
            ("cn-north-1", "dynamodb.cn-north-1.amazonaws.com.cn"),
            ("eusc-de-east-1", "dynamodb.eusc-de-east-1.amazonaws.eu"),
            ("eu-west-1", "dynamodb.eu-west-1.amazonaws.com"),
        ] {
            assert_eq!(host_of_region(region), host);
            assert_eq!(region_of_host(host), Some(region));
        }
    }

    #[test]
    fn the_settings_decide_the_region_first() {
        let server = |host: &str, database: Option<&str>| Server {
            host: host.to_owned(),
            port: 443,
            user: String::new(),
            database: database.map(str::to_owned),
            tls: Tls::Off,
            tunnel: None,
        };
        let host = "dynamodb.us-east-1.amazonaws.com";
        assert_eq!(
            region(&server(host, Some("eu-west-1"))).unwrap(),
            "eu-west-1"
        );
        assert_eq!(region(&server(host, Some(" "))).unwrap(), "us-east-1");
        let error = region(&server("localhost", None)).unwrap_err();
        assert!(error.to_string().contains("Enter the region"), "{error}");
    }

    #[test]
    fn a_password_is_a_secret_key_or_the_output_of_a_command() {
        let now: Timestamp = "2026-12-31T12:00:00Z".parse().unwrap();
        let read = |user: &str, password: &str| credentials(user, Some(&password.into()), now);
        let key = read("AKIA1", "s3cret").unwrap();
        assert_eq!(
            (key.id.as_str(), key.secret.expose_secret()),
            ("AKIA1", "s3cret")
        );
        assert!(key.token.is_none());

        let json = r#"{"Version": 1, "AccessKeyId": "ASIA1", "SecretAccessKey": "s3cret",
            "SessionToken": "t0ken", "Expiration": "2026-12-31T12:00:01+00:00"}"#;
        let key = read("", json).unwrap();
        assert_eq!(
            (key.id.as_str(), key.secret.expose_secret()),
            ("ASIA1", "s3cret")
        );
        assert_eq!(key.token.unwrap().expose_secret(), "t0ken");

        let old = json.replace("12:00:01", "11:59:59");
        for (user, password) in [
            ("", "s3cret"),
            ("AKIA1", ""),
            ("AKIA1", r#"{"SecretAccessKey": "s3cret"}"#),
            (
                "AKIA1",
                r#"{"AccessKeyId": "s3cret", "SecretAccessKey": 7}"#,
            ),
            ("", &old),
        ] {
            let error = read(user, password).unwrap_err();
            assert!(matches!(error, Error::Authentication(_)), "{error:?}");
            assert!(!error.to_string().contains("s3cret"), "{error}");
        }
        assert!(credentials("AKIA1", None, now).is_err());
    }
}
