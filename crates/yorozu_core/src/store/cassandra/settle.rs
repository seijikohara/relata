//! Gives a new content the values that exist only once, such as the current time.

use std::time::{SystemTime, UNIX_EPOCH};

use rustls::crypto::aws_lc_rs;

use super::{
    time,
    value::{BLOB, DATE, DURATION, EMPTY, INET, MAP, SET, TIME, TIMESTAMP, TUPLE, UUID},
};
use crate::{Data, Error, data::Typed};

/// The name for a UUID with the current time. The server has no value with the name.
const TIME_UUID: &str = "TimeUUID";
/// The types of Cassandra that JSON does not have.
const TYPES: [&str; 11] = [
    BLOB, DATE, DURATION, EMPTY, INET, MAP, SET, TIME, TIMESTAMP, TUPLE, UUID,
];
/// The time from the start of the calendar of a UUID, 1582-10-15, to 1970, in units of 100
/// nanoseconds.
const UUID_EPOCH: u128 = 0x01b2_1dd2_1381_4000;
/// The version and the variant of a UUID replace some of its bits.
const VERSION_SHIFT: u32 = 76;
const VERSION_MASK: u128 = 0xf << VERSION_SHIFT;
const VARIANT: u128 = 0b10 << 62;
const VARIANT_MASK: u128 = 0b11 << 62;
/// Marks a node number that is not the address of a network card.
const RANDOM_NODE: u128 = 1 << 40;

/// Replaces `UUID()`, `TimeUUID()`, and `Timestamp()`, and refuses unknown types.
pub(super) fn settle(content: Data) -> Result<Data, Error> {
    match content {
        Data::Object(_) => value(content),
        _ => Err(Error::NotPossible(
            "A row is an object with the names of the columns, such as {\"id\": 1}.".to_owned(),
        )),
    }
}

fn value(data: Data) -> Result<Data, Error> {
    let values = |values: Vec<Data>| values.into_iter().map(value).collect::<Result<Vec<_>, _>>();
    Ok(match data {
        Data::Array(parts) => Data::Array(values(parts)?),
        Data::Object(fields) => {
            let fields = fields.into_iter();
            let fields = fields.map(|(name, field)| Ok((name, value(field)?)));
            Data::Object(fields.collect::<Result<_, Error>>()?)
        }
        Data::Typed(Typed { name, arguments }) => match (name.as_str(), arguments.as_slice()) {
            (UUID, []) => new_uuid(random()?, 4),
            (TIME_UUID, []) => new_uuid(time_uuid(SystemTime::now(), random()?), 1),
            (TIMESTAMP, []) => now(SystemTime::now()),
            (TIME_UUID, _) => {
                return Err(Error::NotPossible(
                    "Write TimeUUID() for the current time, or UUID(\"…\") for an existing value."
                        .to_owned(),
                ));
            }
            (known, _) if TYPES.contains(&known) => Data::typed(name, values(arguments)?),
            _ => {
                return Err(Error::NotPossible(format!(
                    "Cassandra has no type {name}. Use one of the types {}.",
                    TYPES.join(", ")
                )));
            }
        },
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => {
            return Err(Error::NotPossible(
                "Cassandra has no nodes and no relationships.".to_owned(),
            ));
        }
        data => data,
    })
}

fn random() -> Result<u128, Error> {
    let mut bytes = [0; 16];
    let provider = aws_lc_rs::default_provider();
    let filled = provider.secure_random.fill(&mut bytes);
    filled.map_err(|_| Error::NotPossible("The system has no random numbers.".to_owned()))?;
    Ok(u128::from_ne_bytes(bytes))
}

/// Returns the time since 1970.
fn elapsed(now: SystemTime) -> std::time::Duration {
    now.duration_since(UNIX_EPOCH).unwrap_or_default()
}

fn now(now: SystemTime) -> Data {
    let milliseconds = i64::try_from(elapsed(now).as_millis()).unwrap_or(i64::MAX);
    Data::typed(
        TIMESTAMP,
        [match time::timestamp(milliseconds) {
            Some(text) => Data::Text(text),
            None => Data::integer(milliseconds),
        }],
    )
}

/// Arranges the time as a UUID needs it, with a random node and a random sequence.
fn time_uuid(now: SystemTime, random: u128) -> u128 {
    let ticks = elapsed(now).as_nanos() / 100 + UUID_EPOCH;
    let low = ticks & 0xffff_ffff;
    let middle = ticks >> 32 & 0xffff;
    let high = ticks >> 48 & 0x0fff;
    let rest = random & u128::from(u64::MAX) | RANDOM_NODE;
    low << 96 | middle << 80 | high << 64 | rest
}

fn new_uuid(bits: u128, version: u128) -> Data {
    let bits = bits & !VERSION_MASK | version << VERSION_SHIFT;
    let bits = bits & !VARIANT_MASK | VARIANT;
    let digits = format!("{bits:032x}");
    let groups = [0..8, 8..12, 12..16, 16..20, 20..32].map(|range| &digits[range]);
    Data::typed(UUID, [Data::Text(groups.join("-"))])
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn settled(text: &str) -> Result<Data, Error> {
        settle(Data::parse(text).unwrap())
    }

    #[test]
    fn a_new_value_gets_its_content_once() {
        let content = settled(r#"{"a": UUID(), "b": [TimeUUID()], "c": Timestamp(), "d": 1}"#);
        let content = content.unwrap();
        let text = content.to_text();
        let (a, b) = (content.get("a").unwrap(), content.get("b").unwrap());
        let id = a.to_text();
        assert_eq!((&id[..6], &id[20..21]), ("UUID(\"", "4"), "{text}");
        assert!("89ab".contains(&id[25..26]), "{text}");
        assert!(b.to_text().starts_with("[UUID(\""), "{text}");
        assert!(text.contains("Timestamp(\"2"), "{text}");
        // Nothing remains that could get another value.
        assert_eq!(settle(content.clone()).unwrap(), content);
        assert_ne!(settled(r#"{"a": UUID()}"#), settled(r#"{"a": UUID()}"#));
    }

    #[test]
    fn a_time_uuid_contains_the_time() {
        // The time is from RFC 9562, which shows a UUID with the version 1.
        let time = UNIX_EPOCH + Duration::from_secs(1_645_557_742);
        let uuid = new_uuid(time_uuid(time, 0x33c8_9f6b_dece_d846), 1);
        assert_eq!(
            uuid.to_text(),
            r#"UUID("c232ab00-9414-11ec-b3c8-9f6bdeced846")"#
        );
    }

    #[test]
    fn an_unknown_type_has_an_explanation() {
        for (text, part) in [
            (
                r#"{"a": [ObjectId("6774a1c0e5b2f3a4d5c6b7a8")]}"#,
                "ObjectId",
            ),
            (r#"{"a": TimeUUID("x")}"#, "TimeUUID()"),
            ("[1]", "object"),
        ] {
            let error = settled(text).unwrap_err().to_string();
            assert!(error.contains(part), "{error}");
        }
    }
}
