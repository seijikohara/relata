//! Describes a label, a type of relationships, and a database.

use super::{
    Neo4jStore, Place, PlaceKind, Structure, api::SYSTEM, message::Statement, words::quote,
    work::Work,
};
use crate::{Access, Control, Data, Error, Listing};

/// The largest number of nodes or relationships in the sample.
const SAMPLE_SIZE: usize = 1_000;
/// The largest number of relationships that the nodes of the sample supply. One node can
/// have millions of them.
const MAX_RELATIONSHIPS: usize = 10_000;
const INDEXES: &str = "SHOW INDEXES YIELD name, type, entityType, labelsOrTypes, properties, \
                       state, createStatement, owningConstraint \
                       RETURN name, type, entityType, labelsOrTypes, properties, state, \
                       createStatement, owningConstraint ORDER BY name";
const CONSTRAINTS: &str = "SHOW CONSTRAINTS YIELD name, type, entityType, labelsOrTypes, \
                           properties, createStatement \
                           RETURN name, type, entityType, labelsOrTypes, properties, null, \
                           createStatement, null AS owner ORDER BY name";

/// An index or a constraint.
#[derive(Debug, PartialEq, Eq)]
struct Rule {
    name: String,
    kind: String,
    is_for_nodes: bool,
    names: Vec<String>,
    properties: Vec<String>,
    state: String,
    definition: String,
    /// The database creates the index of a constraint by itself.
    has_owner: bool,
}

impl Rule {
    fn read(row: &[Data]) -> Option<Self> {
        let [
            name,
            kind,
            entity,
            names,
            properties,
            state,
            definition,
            owner,
        ] = row
        else {
            return None;
        };
        let text = |data: &Data| data.as_text().unwrap_or_default().to_owned();
        Some(Self {
            name: text(name),
            kind: text(kind),
            is_for_nodes: entity.as_text() == Some("NODE"),
            names: texts(names),
            properties: texts(properties),
            state: text(state),
            definition: text(definition),
            has_owner: *owner != Data::Null,
        })
    }

    fn belongs_to(&self, place: &Place) -> bool {
        let is_same_kind = match place.kind {
            PlaceKind::Label => self.is_for_nodes,
            PlaceKind::RelationshipType => !self.is_for_nodes,
            _ => return true,
        };
        is_same_kind && self.names.iter().any(|name| name == place.name())
    }

    fn row(&self, has_state: bool) -> Vec<String> {
        let mut row = vec![
            self.name.clone(),
            self.kind.clone(),
            self.names.join(", "),
            self.properties.join(", "),
        ];
        if has_state {
            row.push(self.state.clone());
        }
        row
    }
}

fn texts(data: &Data) -> Vec<String> {
    let Data::Array(parts) = data else {
        return Vec::new();
    };
    let texts = parts.iter().filter_map(Data::as_text);
    texts.map(str::to_owned).collect()
}

impl Neo4jStore {
    /// Describes a place.
    pub fn describe(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        let database = self.database(Some(place));
        if database == SYSTEM {
            // The server does not show the graph with its settings.
            return Ok(Structure::default());
        }
        self.api.run(control, Access::Read, async |work| {
            let mut listings = Vec::new();
            if place.kind != PlaceKind::Database {
                listings = samples(work, database, place).await?;
            }
            let read = async |text: &str| {
                let rows = work.rows(database, &Statement::read(text)).await?;
                let rules = rows.iter().filter_map(|row| Rule::read(row));
                let rules: Vec<Rule> = rules.filter(|rule| rule.belongs_to(place)).collect();
                Ok::<_, Error>(rules)
            };
            let indexes = read(INDEXES).await?;
            let constraints = read(CONSTRAINTS).await?;
            listings.push(list("Indexes", &indexes, true));
            listings.push(list("Constraints", &constraints, false));
            Ok(Structure {
                listings,
                definition: definition(&indexes, &constraints),
            })
        })
    }
}

fn list(title: &str, rules: &[Rule], has_state: bool) -> Listing {
    let columns = ["Name", "Type", "Labels or types", "Properties", "State"];
    let count = columns.len() - usize::from(!has_state);
    Listing {
        title: title.to_owned(),
        columns: columns[..count]
            .iter()
            .map(|&name| name.to_owned())
            .collect(),
        rows: rules.iter().map(|rule| rule.row(has_state)).collect(),
        note: None,
    }
}

/// Writes the statements that create the constraints and the other indexes.
fn definition(indexes: &[Rule], constraints: &[Rule]) -> Option<String> {
    let indexes = indexes.iter().filter(|index| !index.has_owner);
    let texts: Vec<&str> = constraints
        .iter()
        .chain(indexes)
        .map(|rule| rule.definition.as_str())
        .filter(|text| !text.is_empty())
        .collect();
    (!texts.is_empty()).then(|| texts.join(";\n") + ";")
}

/// Reads a sample of the nodes or of the relationships.
async fn samples(work: &Work<'_>, database: &str, place: &Place) -> Result<Vec<Listing>, Error> {
    let name = quote(place.name());
    let is_label = place.kind == PlaceKind::Label;
    let sample = match is_label {
        true => format!("MATCH (x:{name}) WITH x LIMIT {SAMPLE_SIZE}"),
        false => format!("MATCH ()-[x:{name}]->() WITH x LIMIT {SAMPLE_SIZE}"),
    };
    let rows = async |end: &str| {
        let statement = Statement::read(format!("{sample} {end}"));
        work.rows(database, &statement).await
    };
    let size = rows("RETURN count(x) AS size").await?;
    let size = size.first().and_then(|row| row.first()?.as_integer());
    let size = size.unwrap_or(0);
    let properties = rows(
        "UNWIND keys(x) AS name RETURN name, collect(DISTINCT valueType(x[name])) AS types, \
         count(*) AS count ORDER BY name",
    )
    .await?;
    let parts = if is_label { "nodes" } else { "relationships" };
    let is_complete = size < i64::try_from(SAMPLE_SIZE).unwrap_or(i64::MAX);
    let note = match is_complete {
        true => format!("The table contains the properties of all {size} {parts}."),
        false => format!("The table comes from a sample of {size} {parts}."),
    };
    let mut listings = vec![Listing {
        title: "Properties".to_owned(),
        columns: ["Name", "Types", "Share"].map(str::to_owned).into(),
        rows: properties
            .iter()
            .filter_map(|row| property(row, size))
            .collect(),
        note: Some(note),
    }];
    if is_label {
        let relationships = rows(&format!(
            "MATCH (x)-[r]-(other) WITH x, r, other LIMIT {MAX_RELATIONSHIPS} \
             RETURN type(r) AS type, startNode(r) = x AS isOutgoing, labels(other) AS labels, \
             count(*) AS count ORDER BY type, isOutgoing DESC, count DESC"
        ))
        .await?;
        listings.push(Listing {
            title: "Relationships".to_owned(),
            columns: ["Type", "Direction", "Other node", "Number in the sample"]
                .map(str::to_owned)
                .into(),
            rows: relationships
                .iter()
                .filter_map(|row| relationship(row))
                .collect(),
            note: Some(format!(
                "The table comes from at most {MAX_RELATIONSHIPS} relationships of {size} nodes."
            )),
        });
    }
    Ok(listings)
}

/// Writes the row of a property.
fn property(row: &[Data], size: i64) -> Option<Vec<String>> {
    let [name, types, count] = row else {
        return None;
    };
    // Every value of a property exists, so the server adds the words to each type.
    let mut types: Vec<String> = texts(types)
        .iter()
        .map(|name| name.replace(" NOT NULL", ""))
        .collect();
    types.sort_unstable();
    let count = count.as_integer()?;
    // A rare property does not look as if it does not exist.
    let percent = (count * 100 / size.max(1)).max(1);
    Some(vec![
        name.as_text()?.to_owned(),
        types.join(", "),
        format!("{percent}%"),
    ])
}

fn relationship(row: &[Data]) -> Option<Vec<String>> {
    let [kind, is_outgoing, labels, count] = row else {
        return None;
    };
    let direction = match is_outgoing {
        Data::Bool(true) => "Outgoing",
        _ => "Incoming",
    };
    Some(vec![
        kind.as_text()?.to_owned(),
        direction.to_owned(),
        texts(labels).join(", "),
        count.as_integer()?.to_string(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, entity: &str, label: &str, owner: Data) -> Rule {
        let list = |text: &str| Data::Array(vec![Data::text(text)]);
        let definition = Data::text(format!("CREATE {name}"));
        let parts = [
            Data::text(name),
            Data::text("RANGE"),
            Data::text(entity),
            list(label),
            list("total"),
            Data::text("ONLINE"),
            definition,
            owner,
        ];
        Rule::read(&parts).unwrap()
    }

    #[test]
    fn a_place_has_its_own_rules() {
        let shop = Place::new(PlaceKind::Label, ["neo4j", "Shop"]);
        assert!(rule("a", "NODE", "Shop", Data::Null).belongs_to(&shop));
        assert!(!rule("a", "RELATIONSHIP", "Shop", Data::Null).belongs_to(&shop));
        assert!(!rule("a", "NODE", "Other", Data::Null).belongs_to(&shop));
        let database = Place::new(PlaceKind::Database, ["neo4j"]);
        assert!(rule("a", "RELATIONSHIP", "Other", Data::Null).belongs_to(&database));
    }

    #[test]
    fn the_index_of_a_constraint_is_not_in_the_definition() {
        let indexes = [
            rule("owned", "NODE", "Shop", Data::text("unique")),
            rule("free", "NODE", "Shop", Data::Null),
        ];
        let constraints = [rule("unique", "NODE", "Shop", Data::Null)];
        assert_eq!(
            definition(&indexes, &constraints).unwrap(),
            "CREATE unique;\nCREATE free;"
        );
        assert_eq!(definition(&indexes[..1], &[]), None);
        let listing = list("Constraints", &constraints, false);
        assert_eq!(listing.rows[0], ["unique", "RANGE", "Shop", "total"]);
        assert_eq!(listing.columns.len(), 4);
    }

    #[test]
    fn a_property_has_its_types_and_its_share() {
        let types = ["STRING NOT NULL", "LIST<INTEGER NOT NULL> NOT NULL"];
        let types = Data::Array(types.map(Data::text).into());
        let row = [Data::text("a"), types, Data::integer(1)];
        assert_eq!(
            property(&row, 1000).unwrap(),
            ["a", "LIST<INTEGER>, STRING", "1%"]
        );
    }
}
