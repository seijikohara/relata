//! The commands of the extensions for JSON, search, time series, and probable values.

/// Separates the name of an extension from the name of its command.
const SEPARATOR: char = '.';

/// The commands that only read. The mark of the server is not sufficient: Redis Stack 7
/// marks `FT.DICTADD` as reading, and Redis 8.4 marks `FT.CONFIG SET` as reading.
const READING: &str = "json.arrindex json.arrlen json.get json.mget json.objkeys json.objlen \
                       json.resp json.strlen json.type \
                       ft._list ft.aggregate ft.dictdump ft.explain ft.explaincli ft.hybrid \
                       ft.info ft.profile ft.search ft.spellcheck ft.sugget ft.suglen \
                       ft.syndump ft.tagvals \
                       ts.get ts.info ts.mget ts.mrange ts.mrevrange ts.queryindex ts.range \
                       ts.revrange \
                       bf.card bf.exists bf.info bf.mexists bf.scandump \
                       cf.count cf.exists cf.info cf.mexists cf.scandump \
                       cms.info cms.query \
                       topk.count topk.info topk.list topk.query \
                       tdigest.byrank tdigest.byrevrank tdigest.cdf tdigest.info tdigest.max \
                       tdigest.min tdigest.quantile tdigest.rank tdigest.revrank \
                       tdigest.trimmed_mean";

/// The commands that read only with these parts.
const READING_PARTS: [(&str, &[&str]); 2] =
    [("ft.config", &["get", "help"]), ("ft.cursor", &["read"])];

/// Returns whether a command belongs to an extension.
pub(super) fn is_extension(name: &str) -> bool {
    name.contains(SEPARATOR)
}

/// Returns the commands that read with all their arguments.
pub(super) fn reading() -> impl Iterator<Item = &'static str> {
    READING.split_whitespace()
}

/// Returns whether a command is a known reader. The names have lower case.
pub(super) fn reads(name: &str, part: &str) -> bool {
    reading().any(|known| known == name)
        || READING_PARTS
            .iter()
            .any(|(known, parts)| *known == name && parts.contains(&part))
}
