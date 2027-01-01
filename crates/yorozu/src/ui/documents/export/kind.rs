//! The formats of the file, and their texts on the sheet.

use yorozu_core::StoreKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Json,
    Lines,
    Csv,
}

impl FileKind {
    pub const ALL: [Self; 3] = [Self::Json, Self::Lines, Self::Csv];

    pub fn label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Lines => "NDJSON",
            Self::Csv => "CSV",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Lines => "ndjson",
            Self::Csv => "csv",
        }
    }

    /// Returns whether JSON can keep the types of the numbers.
    pub fn has_canonical_form(self, store: StoreKind) -> bool {
        self != Self::Csv && store == StoreKind::MongoDb
    }

    pub fn explanation(self, store: StoreKind) -> &'static str {
        match (self, store) {
            (Self::Csv, StoreKind::Neo4j) => {
                "A column for each property. Lists are JSON. A missing property is empty. A \
                 property with the name of another column starts with “properties.”, such as \
                 properties.type."
            }
            (Self::Csv, StoreKind::DynamoDb) => {
                "A column for each attribute, and the key first. Lists, maps, and sets are JSON. \
                 A missing attribute and NULL are both empty."
            }
            (Self::Csv, StoreKind::Cassandra) => {
                "A column for each column of the table. Lists, maps, sets, and tuples are JSON. \
                 Null is empty."
            }
            (Self::Csv, _) => {
                "A column for each outer field. Lists and documents are JSON. A field without a \
                 value and null are both empty."
            }
            (Self::Json, StoreKind::MongoDb) => {
                "One array. The types of MongoDB have the names of Extended JSON, such as $oid."
            }
            (Self::Lines, StoreKind::MongoDb) => {
                "One document in each line. The types of MongoDB have the names of Extended JSON, \
                 such as $oid."
            }
            (Self::Json, StoreKind::Search) => {
                "One array. A document starts with _id. A document of an alias or of a data \
                 stream starts with _index."
            }
            (Self::Lines, StoreKind::Search) => {
                "One document in each line. A document starts with _id. A document of an alias or \
                 of a data stream starts with _index."
            }
            (Self::Json, StoreKind::DynamoDb) => {
                "One array. Sets are lists. Binary values are texts in Base64."
            }
            (Self::Lines, StoreKind::DynamoDb) => {
                "One item in each line. Sets are lists. Binary values are texts in Base64."
            }
            (Self::Json, StoreKind::Cassandra) => {
                "One array. Sets and tuples are lists, and maps are lists of pairs. Other types, \
                 such as UUIDs and dates, are texts."
            }
            (Self::Lines, StoreKind::Cassandra) => {
                "One row in each line. Sets and tuples are lists, and maps are lists of pairs. \
                 Other types, such as UUIDs and dates, are texts."
            }
            (Self::Json, _) => "One array. The types of Neo4j, such as dates, are texts.",
            (Self::Lines, _) => {
                "One object in each line. The types of Neo4j, such as dates, are texts."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explanation_names_only_the_types_of_the_product() {
        for kind in FileKind::ALL {
            let dynamodb = kind.explanation(StoreKind::DynamoDb);
            assert!(dynamodb.contains("ets are"), "{dynamodb}");
            let cassandra = kind.explanation(StoreKind::Cassandra);
            assert!(cassandra.contains("uples are"), "{cassandra}");
            for text in [dynamodb, cassandra] {
                assert!(!text.contains("Neo4j") && !text.contains("$oid"), "{text}");
            }
            assert!(!kind.has_canonical_form(StoreKind::DynamoDb));
        }
    }
}
