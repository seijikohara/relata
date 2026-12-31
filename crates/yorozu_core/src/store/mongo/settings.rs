//! The settings for the driver.

use std::{io::Write as _, path::Path, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use mongodb::options::{
    AuthMechanism, ClientOptions, ConnectionString, Credential, Socks5Proxy, Tls as DriverTls,
    TlsOptions,
};
use secrecy::{ExposeSecret as _, SecretString};
use tempfile::NamedTempFile;

use super::failure;
use crate::{Cluster, Error, Tls, tls};

/// The name that the server shows in its log and in its list of operations.
const APP_NAME: &str = "Yorozu";
/// A sign-in in the URL. The driver ignores `authSource` in a URL without a user name.
/// The real name and the password follow later, so no error can contain them.
const PLACEHOLDER: &str = "user:password@";
/// Any server, because the check of the options needs a complete URL.
const CHECKED_HOST: &str = "db.example.com";
/// The part of the time limit for the search of a server, in percent. The driver then
/// explains the problem before the limit of the sign-in ends.
const SELECTION_PERCENT: u32 = 90;
/// The characters that would change the meaning of the URL.
const FORBIDDEN_IN_HOST: [char; 7] = ['/', '?', '#', '@', ',', '%', '['];
/// The options that contain a user name, a password, or a token.
const SECRETS: [&str; 5] = [
    "username",
    "password",
    "authmechanismproperties",
    "proxyusername",
    "proxypassword",
];
/// The length of a line in a PEM file.
const PEM_LINE: usize = 64;

/// The settings for a client of the driver.
pub(super) struct Settings {
    pub options: ClientOptions,
    /// The trusted certificate authorities. The driver reads the file for each connection.
    pub authorities: Option<NamedTempFile>,
}

impl Cluster {
    /// Checks the options before the app saves them, without a connection. The method
    /// rejects unknown options, options with a field of their own, and options that can
    /// contain a secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotPossible`]. The text never contains the value of an option.
    pub fn check_options(&self) -> Result<(), Error> {
        check_options(&self.options)?;
        let mut cluster = self.clone();
        // The host has its own check.
        cluster.server.host = CHECKED_HOST.to_owned();
        let Err(error) = ConnectionString::parse(url(&cluster)?) else {
            return Ok(());
        };
        let error = failure::from_driver(&error).error;
        let text = error.to_string();
        let mut values = self.options.split('&').filter_map(|option| {
            let (_, value) = option.split_once('=')?;
            Some(value).filter(|value| !value.is_empty())
        });
        // A few errors of the driver repeat the value.
        if values.any(|value| value.contains('%') || text.contains(value)) {
            return Err(Error::NotPossible(
                "The options contain an unknown option or a value that is not valid.".to_owned(),
            ));
        }
        Err(error)
    }
}

/// Creates the settings. `proxy` is the local port of the SSH tunnel.
pub(super) async fn create(
    cluster: &Cluster,
    password: Option<&SecretString>,
    proxy: Option<u16>,
    limit: Duration,
) -> Result<Settings, Error> {
    let server = &cluster.server;
    let given = check_options(&cluster.options)?;
    let mut options = ClientOptions::parse(url(cluster)?)
        .await
        .map_err(|error| failure::from_driver(&error).error)?;
    options.app_name = Some(APP_NAME.to_owned());
    options.connect_timeout = Some(limit);
    options.server_selection_timeout = Some(limit * SELECTION_PERCENT / 100);
    options.credential = credential(options.credential, cluster, password)?;
    // Without the name of a group, the user wants exactly the given server.
    let has_topology = ["replicaset", "directconnection", "loadbalanced"]
        .iter()
        .any(|name| given.iter().any(|given| given == name));
    if !cluster.is_seed_list && !has_topology {
        options.direct_connection = Some(true);
    }
    options.socks5_proxy = proxy.map(|port| {
        Socks5Proxy::builder()
            .host("127.0.0.1".to_owned())
            .port(port)
            .build()
    });
    let authorities = match &server.tls {
        Tls::Verified { ca_file } => Some(write_authorities(ca_file.as_deref())?),
        Tls::Off | Tls::Unverified => None,
    };
    options.tls = Some(match &server.tls {
        Tls::Off => DriverTls::Disabled,
        Tls::Unverified | Tls::Verified { .. } => {
            let mut tls = TlsOptions::default();
            tls.allow_invalid_certificates = Some(server.tls == Tls::Unverified);
            tls.ca_file_path = authorities.as_ref().map(|file| file.path().to_owned());
            DriverTls::Enabled(tls)
        }
    });
    Ok(Settings {
        options,
        authorities,
    })
}

/// Returns the names of the options in lowercase. Rejects the options that have a field
/// of their own. An error never contains a value.
fn check_options(options: &str) -> Result<Vec<String>, Error> {
    let not_possible = |text: String| Err(Error::NotPossible(text));
    if options.contains("://") || options.contains('@') {
        return not_possible(
            "The options contain an address. Enter only the part of the URL after the question \
             mark, without a password."
                .to_owned(),
        );
    }
    let mut names = Vec::new();
    for option in options.split('&').filter(|option| !option.is_empty()) {
        let (name, value) = option.split_once('=').unwrap_or((option, ""));
        let name = name.to_lowercase();
        if SECRETS.contains(&name.as_str()) {
            return not_possible(format!(
                "The option {name} can contain a secret. Enter the user name and the password in \
                 their own fields."
            ));
        }
        if name.starts_with("tls") || name.starts_with("ssl") {
            return not_possible(format!(
                "Yorozu does not use the option {name}. Select the encryption in the settings of \
                 the connection."
            ));
        }
        if name.starts_with("proxy") {
            return not_possible(format!(
                "Yorozu does not use the option {name}. Use the SSH tunnel in the settings of the \
                 connection."
            ));
        }
        if name == "w" && value == "0" {
            return not_possible(
                "With the option w=0, the server does not report whether a change succeeded. \
                 Remove the option."
                    .to_owned(),
            );
        }
        names.push(name);
    }
    Ok(names)
}

/// Writes the URL without the user name and without the password.
fn url(cluster: &Cluster) -> Result<String, Error> {
    let host = cluster.server.host.trim();
    if host.is_empty() || host.contains(FORBIDDEN_IN_HOST) || host.contains(char::is_whitespace) {
        return Err(Error::NotPossible(
            "The name of the server is not valid. Enter one name or one IP address.".to_owned(),
        ));
    }
    let user = match cluster.server.user.as_str() {
        "" => "",
        _ => PLACEHOLDER,
    };
    let options = cluster.options.trim_matches(['?', '&']);
    if cluster.is_seed_list {
        return Ok(format!("mongodb+srv://{user}{host}/?{options}"));
    }
    let port = cluster.server.port;
    Ok(if host.contains(':') {
        format!("mongodb://{user}[{host}]:{port}/?{options}")
    } else {
        format!("mongodb://{user}{host}:{port}/?{options}")
    })
}

/// Adds the user name and the password to the settings of the URL.
fn credential(
    parsed: Option<Credential>,
    cluster: &Cluster,
    password: Option<&SecretString>,
) -> Result<Option<Credential>, Error> {
    if cluster.server.user.is_empty() {
        return Ok(parsed);
    }
    let mut credential = parsed.unwrap_or_default();
    let sends_password = credential.mechanism == Some(AuthMechanism::Plain);
    if sends_password && !cluster.server.tls.identifies_server() {
        return Err(Error::PlainPassword);
    }
    credential.username = Some(cluster.server.user.clone());
    // The server decides whether an empty password is valid.
    credential.password =
        Some(password.map_or_else(String::new, |password| password.expose_secret().to_owned()));
    Ok(Some(credential))
}

/// Writes the trusted certificates to a file, because the driver reads only files.
fn write_authorities(ca_file: Option<&Path>) -> Result<NamedTempFile, Error> {
    let failed = |error: std::io::Error| Error::Tls(format!("Cannot write a file: {error}"));
    let mut file = NamedTempFile::new().map_err(failed)?;
    let mut text = String::new();
    for certificate in tls::authorities(ca_file)? {
        text.push_str("-----BEGIN CERTIFICATE-----\n");
        let mut rest = BASE64.encode(&certificate);
        while !rest.is_empty() {
            let next = rest.split_off(rest.len().min(PEM_LINE));
            text.push_str(&rest);
            text.push('\n');
            rest = next;
        }
        text.push_str("-----END CERTIFICATE-----\n");
    }
    file.write_all(text.as_bytes()).map_err(failed)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use mongodb::options::ServerAddress;

    use super::*;
    use crate::Server;

    const LIMIT: Duration = Duration::from_secs(10);

    fn cluster(user: &str, tls: Tls, options: &str) -> Cluster {
        Cluster {
            server: Server {
                host: "db.example.com".to_owned(),
                port: 27018,
                user: user.to_owned(),
                database: Some("shop".to_owned()),
                tls,
                tunnel: None,
            },
            is_seed_list: false,
            options: options.to_owned(),
        }
    }

    async fn options(cluster: &Cluster, proxy: Option<u16>) -> Result<ClientOptions, Error> {
        let password = SecretString::from("se:cr@t/%".to_owned());
        let settings = create(cluster, Some(&password), proxy, LIMIT).await?;
        Ok(settings.options)
    }

    #[tokio::test]
    async fn the_sign_in_is_not_a_part_of_the_url() {
        let cluster = cluster("a@b:c", Tls::Off, "authSource=crm");
        assert!(!url(&cluster).unwrap().contains("a@b"));
        let options = options(&cluster, None).await.unwrap();
        let credential = options.credential.clone().unwrap();
        assert_eq!(credential.username.as_deref(), Some("a@b:c"));
        assert_eq!(credential.password.as_deref(), Some("se:cr@t/%"));
        assert_eq!(credential.source.as_deref(), Some("crm"));
        assert!(!format!("{options:?}").contains("se:cr@t"));
        let address = ServerAddress::Tcp {
            host: "db.example.com".to_owned(),
            port: Some(27018),
        };
        assert_eq!(options.hosts, [address]);
        assert_eq!(options.app_name.as_deref(), Some("Yorozu"));
        assert_eq!(options.connect_timeout, Some(LIMIT));
        assert_eq!(
            options.server_selection_timeout,
            Some(Duration::from_secs(9))
        );
    }

    #[tokio::test]
    async fn one_server_gets_a_direct_connection() {
        for (text, is_direct) in [
            ("", Some(true)),
            ("retryReads=false", Some(true)),
            ("replicaSet=rs0", None),
            ("directConnection=false", Some(false)),
        ] {
            let options = options(&cluster("", Tls::Off, text), None).await.unwrap();
            assert_eq!(options.direct_connection, is_direct, "{text}");
            assert_eq!(options.credential, None, "{text}");
        }
    }

    #[tokio::test]
    async fn the_encryption_comes_from_its_own_field() {
        let off = options(&cluster("", Tls::Off, ""), None).await.unwrap();
        assert_eq!(off.tls, Some(DriverTls::Disabled));
        let cluster_with = |tls| cluster("", tls, "");
        let unverified = cluster_with(Tls::Unverified);
        let settings = create(&unverified, None, Some(4000), LIMIT).await.unwrap();
        let Some(DriverTls::Enabled(tls)) = settings.options.tls else {
            panic!("The connection has no encryption");
        };
        assert_eq!(tls.allow_invalid_certificates, Some(true));
        assert!(settings.authorities.is_none());
        let proxy = settings.options.socks5_proxy.unwrap();
        assert_eq!((proxy.host.as_str(), proxy.port), ("127.0.0.1", Some(4000)));

        let tls = Tls::Verified { ca_file: None };
        let settings = create(&cluster_with(tls), None, None, LIMIT).await.unwrap();
        let Some(DriverTls::Enabled(tls)) = settings.options.tls else {
            panic!("The connection has no encryption");
        };
        assert_eq!(tls.allow_invalid_certificates, Some(false));
        let file = settings.authorities.unwrap();
        assert_eq!(tls.ca_file_path.as_deref(), Some(file.path()));
        // The file has the same certificates as the source.
        let written = tls::authorities(Some(file.path())).unwrap();
        assert_eq!(written, tls::authorities(None).unwrap());
    }

    #[tokio::test]
    async fn an_option_cannot_replace_a_field() {
        for text in [
            "tls=false",
            "SSL=true",
            "tlsInsecure=true",
            "tlsCAFile=/hunter2.pem",
            "authMechanismProperties=AWS_SESSION_TOKEN:hunter2",
            "password=hunter2",
            "proxyHost=hunter2",
            "mongodb://app:hunter2@db/",
            "app:hunter2@db",
            "w=0",
        ] {
            let error = options(&cluster("app", Tls::Off, text), None)
                .await
                .unwrap_err();
            assert!(matches!(error, Error::NotPossible(_)), "{text}: {error:?}");
            assert!(!error.to_string().contains("hunter2"), "{error}");
        }
        for text in [
            "authMechanismProperties=AWS_SESSION_TOKEN:hunter2",
            "tls=hunter2",
            "unknown=hunter2",
            "hunter2",
            "readPreference=hunter2",
            "readPreference=h%75nter2",
            "authMechanism=hunter2",
            "maxPoolSize=hunter2",
        ] {
            for is_seed_list in [false, true] {
                let mut cluster = cluster("", Tls::Off, text);
                cluster.is_seed_list = is_seed_list;
                let error = cluster.check_options().unwrap_err();
                assert!(matches!(error, Error::NotPossible(_)), "{text}: {error:?}");
                assert!(!error.to_string().contains("hunter2"), "{error}");
            }
        }
        for text in ["", "replicaSet=rs0&authSource=a%26b", "retryReads=false&"] {
            assert_eq!(
                cluster("", Tls::Off, text).check_options(),
                Ok(()),
                "{text}"
            );
        }
        let error = options(&cluster("app", Tls::Off, "maxPool=1"), None).await;
        assert!(error.unwrap_err().to_string().contains("maxpoolsize"));
    }

    #[tokio::test]
    async fn a_plain_password_needs_a_known_server() {
        let text = "authMechanism=PLAIN&authSource=$external";
        for tls in [Tls::Off, Tls::Unverified] {
            let result = options(&cluster("app", tls, text), None).await;
            assert_eq!(result.unwrap_err(), Error::PlainPassword);
        }
        let tls = Tls::Verified { ca_file: None };
        assert!(options(&cluster("app", tls, text), None).await.is_ok());
    }

    #[test]
    fn a_host_cannot_change_the_url() {
        let mut cluster = cluster("", Tls::Off, "?replicaSet=rs0&");
        let start = "mongodb://db.example.com:27018/?replicaSet=rs0";
        assert_eq!(url(&cluster).unwrap(), start);
        cluster.server.host = "::1".to_owned();
        let start = "mongodb://[::1]:27018/?replicaSet=rs0";
        assert_eq!(url(&cluster).unwrap(), start);
        cluster.is_seed_list = true;
        cluster.server.host = "db.example.com".to_owned();
        let start = "mongodb+srv://db.example.com/?replicaSet=rs0";
        assert_eq!(url(&cluster).unwrap(), start);
        for host in ["", "a,b", "u:p@db", "db/x", "db?tls=false", "a b"] {
            cluster.server.host = host.to_owned();
            assert!(url(&cluster).is_err(), "{host}");
        }
    }
}
