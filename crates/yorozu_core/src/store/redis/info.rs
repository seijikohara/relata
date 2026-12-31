//! The description of a server from the command `INFO`.

use std::collections::HashMap;

use redis::Value;

use super::{reply::text, wire::field};
use crate::Error;

/// The first supported version. It has the option `KEEPTTL` and the filter for types.
const FIRST_VERSION: u32 = 6;
/// The names of the products, and the lines of `INFO` with their versions.
const PRODUCTS: [(&str, &str); 3] = [
    ("Dragonfly", "dragonfly_version"),
    ("Valkey", "valkey_version"),
    ("Redis", "redis_version"),
];

/// The lines of the answer of `INFO`.
#[derive(Clone, Debug, Default)]
pub(super) struct Info(HashMap<String, String>);

/// The number of the keys of a database.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct KeyCount {
    pub keys: u64,
    /// The number of the keys that the server deletes later.
    pub expiring: u64,
    /// The average time until the server deletes such a key, in milliseconds.
    pub average_time: u64,
}

impl Info {
    /// Reads answers. A server can forbid the command, so an answer can be an error.
    pub fn read<'a>(answers: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut lines = HashMap::new();
        for answer in answers {
            for line in text(answer).unwrap_or_default().lines() {
                if let Some((name, value)) = line.split_once(':') {
                    lines.insert(name.to_owned(), value.trim().to_owned());
                }
            }
        }
        Self(lines)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn is_cluster(&self) -> bool {
        self.get("cluster_enabled") == Some("1") || self.get("redis_mode") == Some("cluster")
    }

    /// Returns the name and the version of the product. `greeting` is the answer of
    /// `HELLO`, for a server that forbids `INFO`.
    pub fn product(&self, greeting: Option<&Value>) -> Result<(String, String), Error> {
        let known = PRODUCTS
            .into_iter()
            .find_map(|(product, line)| Some((product, self.get(line)?.to_owned())));
        let greeted = |name| greeting.and_then(|greeting| text(field(greeting, name)?));
        let (mut product, version) = known.unwrap_or_else(|| {
            let is_valkey = greeted("server").is_some_and(|server| server == "valkey");
            let product = if is_valkey { "Valkey" } else { "Redis" };
            (product, greeted("version").unwrap_or_default())
        });
        if self
            .get("executable")
            .is_some_and(|path| path.contains("keydb"))
        {
            product = "KeyDB";
        }
        let major = version
            .split('.')
            .next()
            .and_then(|major| major.parse().ok());
        if major.is_some_and(|major: u32| major < FIRST_VERSION) && product == "Redis" {
            return Err(Error::NotPossible(format!(
                "Yorozu needs Redis {FIRST_VERSION}.0 or later. The server has the version \
                 {version}."
            )));
        }
        let mut product = product.to_owned();
        if self.is_cluster() {
            product.push_str(" (one server of a cluster)");
        }
        Ok((product, version))
    }

    /// Returns the databases with keys, by their numbers.
    pub fn databases(&self) -> Vec<(u32, KeyCount)> {
        let mut databases: Vec<(u32, KeyCount)> = self
            .0
            .iter()
            .filter_map(|(name, value)| {
                let number = name.strip_prefix("db")?.parse().ok()?;
                let mut count = KeyCount::default();
                for part in value.split(',') {
                    let (name, value) = part.split_once('=')?;
                    let value = value.parse().unwrap_or_default();
                    match name {
                        "keys" => count.keys = value,
                        "expires" => count.expiring = value,
                        "avg_ttl" => count.average_time = value,
                        _ => {}
                    }
                }
                Some((number, count))
            })
            .collect();
        databases.sort_unstable_by_key(|(number, _)| *number);
        databases
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(text: &str) -> Info {
        let answers = [Value::BulkString(text.into()), Value::Nil];
        Info::read(&answers)
    }

    fn product(text: &str) -> (String, String) {
        info(text).product(None).unwrap()
    }

    #[test]
    fn each_product_has_its_name() {
        let pair = |name: &str, version: &str| (name.to_owned(), version.to_owned());
        assert_eq!(
            product("# Server\r\nredis_version:8.12.2\r\nredis_mode:standalone\r\n"),
            pair("Redis", "8.12.2")
        );
        assert_eq!(
            product("redis_version:7.2.4\r\nserver_name:valkey\r\nvalkey_version:9.2.2\r\n"),
            pair("Valkey", "9.2.2")
        );
        assert_eq!(
            product("redis_version:7.4.0\r\ndragonfly_version:df-v1.30.0\r\n"),
            pair("Dragonfly", "df-v1.30.0")
        );
        assert_eq!(
            product("redis_version:6.3.4\r\nexecutable:/usr/bin/keydb-server\r\n"),
            pair("KeyDB", "6.3.4")
        );
        assert_eq!(
            product("redis_version:7.2.0\r\ncluster_enabled:1\r\n").0,
            "Redis (one server of a cluster)"
        );
        let error = info("redis_version:5.0.7").product(None).unwrap_err();
        assert!(error.to_string().contains("Redis 6.0"), "{error}");
    }

    #[test]
    fn a_server_without_info_has_the_name_of_the_greeting() {
        let pair = |name: &str, value: &str| {
            (
                Value::BulkString(name.into()),
                Value::BulkString(value.into()),
            )
        };
        let greeting = Value::Map(vec![pair("server", "valkey"), pair("version", "8.1.0")]);
        let (product, version) = Info::default().product(Some(&greeting)).unwrap();
        assert_eq!((product.as_str(), version.as_str()), ("Valkey", "8.1.0"));
        assert_eq!(Info::default().product(None).unwrap().0, "Redis");
    }

    #[test]
    fn the_key_space_has_numbers() {
        let info = info("db10:keys=1,expires=0\r\ndb2:keys=5,expires=3,avg_ttl=900,subexpiry=0");
        let count = KeyCount {
            keys: 5,
            expiring: 3,
            average_time: 900,
        };
        let databases = info.databases();
        assert_eq!(databases[0], (2, count));
        assert_eq!(databases[1].0, 10);
    }
}
