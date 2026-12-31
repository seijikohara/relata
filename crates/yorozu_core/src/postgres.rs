//! The connection to PostgreSQL and Aurora PostgreSQL.
//!
//! The extended protocol with values as text supports every type, and it stops
//! at any row without a cancellation. The crate `tokio-postgres` hides these
//! features and the state of the transaction, so this module uses the messages
//! of `postgres-protocol`.

mod wire;

use std::{collections::HashMap, ops::ControlFlow, sync::Arc};

use fallible_iterator::FallibleIterator as _;
use postgres_protocol::{
    Oid,
    message::{
        backend::{CommandCompleteBody, DataRowBody, Message, RowDescriptionBody},
        frontend,
    },
};
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use crate::{
    Access, Column, Engine, Error, Kind, Row, ServerInfo, Target, Value, array,
    connection::Connector,
    link::{Link, Sink, Work},
};

use wire::{Cancellation, Wire, encoded, lost, unexpected};

/// The code for a statement that a cancellation ended.
const CANCELED: &str = "57014";
/// The name of the statement that reads the names of types. The statement of
/// the user has no name, so both exist at the same time.
const LOOKUP: &str = "yorozu_types";
/// The format code for values as text.
const TEXT_FORMAT: i16 = 0;
/// The object codes of the protocol.
const STATEMENT: u8 = b'S';
const PORTAL: u8 = b'P';
/// Settings that make the text of a value exact. They do not change the data.
const SETTINGS: &str = "SET extra_float_digits = 1; SET bytea_output = 'hex'";

/// A connection to PostgreSQL.
#[derive(Debug)]
pub(crate) struct PostgresLink {
    wire: Wire,
    info: ServerInfo,
    /// The types by their identifier and their modifier, for example the length.
    types: HashMap<(Oid, i32), Type>,
}

/// How to show and read a type.
#[derive(Clone, Debug)]
struct Type {
    name: String,
    kind: Kind,
    /// The kind of the elements of an array.
    element: Kind,
}

impl Link for PostgresLink {
    const ENGINE: Engine = Engine::PostgreSql;

    async fn connect(
        connector: &Arc<Connector>,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let Target::PostgreSql(server) = &connector.profile.target else {
            return Err(Error::Closed);
        };
        let wire = Wire::connect(connector, server, password, token).await?;
        let mut link = Self {
            info: ServerInfo {
                product: "PostgreSQL".to_owned(),
                version: wire.version.clone(),
                database: None,
            },
            wire,
            types: HashMap::new(),
        };
        encoded(frontend::query(SETTINGS, &mut link.wire.output))?;
        link.wire.send().await?;
        link.wire
            .until_ready(1, &mut Cancellation::new(token))
            .await?;
        let database = link
            .fetch(&Work::read("SELECT current_database()"), token)
            .await?;
        link.info.database = Some(database.lines());
        Ok(link)
    }

    fn info(&self) -> ServerInfo {
        self.info.clone()
    }

    async fn run(
        &mut self,
        work: &Work<'_>,
        sink: &mut Sink<'_, '_>,
        token: &CancellationToken,
    ) -> Result<(), Error> {
        if work.text.contains('\0') {
            return Err(Error::NotPossible(
                "PostgreSQL does not support the character NUL. Remove it from the statement."
                    .to_owned(),
            ));
        }
        let mut cancellation = Cancellation::new(token);
        let result = self.execute(work, sink, &mut cancellation).await;
        if matches!(&result, Err(error) if error.is_connection_lost()) {
            return result;
        }
        // The message ends the statement, and commits it outside a transaction.
        // It also closes a result with more rows.
        encoded(frontend::close(PORTAL, "", &mut self.wire.output))?;
        frontend::sync(&mut self.wire.output);
        let mut count = 1;
        if work.is_read_only {
            encoded(frontend::query("COMMIT", &mut self.wire.output))?;
            count += 1;
        }
        self.wire.send().await?;
        let end = self.wire.until_ready(count, &mut cancellation).await;
        for notice in std::mem::take(&mut self.wire.notices) {
            sink.notice(notice).await;
        }
        match result.and(end) {
            Err(Error::Server(error)) if error.code == CANCELED && token.is_cancelled() => {
                Err(Error::Canceled)
            }
            Ok(()) if cancellation.is_sent() && work.access == Access::Read => Err(Error::Canceled),
            result => result,
        }
    }

    async fn explain(
        &mut self,
        work: &Work<'_>,
        token: &CancellationToken,
    ) -> Result<String, Error> {
        let text = format!("EXPLAIN (FORMAT TEXT) {}", work.text);
        let plan = Work {
            text: &text,
            ..*work
        };
        Ok(self.fetch(&plan, token).await?.lines())
    }

    async fn ping(&mut self) -> Result<(), Error> {
        frontend::sync(&mut self.wire.output);
        self.wire.send().await?;
        let token = CancellationToken::new();
        self.wire
            .until_ready(1, &mut Cancellation::new(&token))
            .await
    }

    fn is_in_transaction(&self) -> bool {
        self.wire.is_in_transaction()
    }

    async fn close(mut self) {
        frontend::terminate(&mut self.wire.output);
        // The server notices the end of the connection in any case.
        let _ = self.wire.send().await;
    }
}

impl PostgresLink {
    /// Runs a statement up to its last message. The caller ends it.
    async fn execute(
        &mut self,
        work: &Work<'_>,
        sink: &mut Sink<'_, '_>,
        cancellation: &mut Cancellation<'_>,
    ) -> Result<(), Error> {
        let output = &mut self.wire.output;
        if work.is_read_only {
            encoded(frontend::query("BEGIN READ ONLY", output))?;
        }
        encoded(frontend::parse("", work.text, [], output))?;
        encoded(frontend::describe(STATEMENT, "", output))?;
        frontend::flush(output);
        self.wire.send().await?;
        if work.is_read_only {
            self.wire.until_ready(1, cancellation).await?;
        }
        let mut types = Vec::new();
        loop {
            match self.wire.next(cancellation).await? {
                Message::ParseComplete | Message::ParameterDescription(_) => {}
                Message::RowDescription(body) => {
                    let fields = fields(&body)?;
                    types = self.types(&fields, cancellation).await?;
                    let columns = fields.into_iter().zip(&types).map(|(field, item)| Column {
                        name: field.name,
                        type_name: item.name.clone(),
                        kind: item.kind,
                    });
                    sink.columns(columns.collect()).await;
                    break;
                }
                Message::NoData => break,
                _ => return Err(unexpected()),
            }
        }
        self.bind("")?;
        // A change must reach its end, so the server sends all rows of it.
        let mut needs_rows = true;
        let limit = |sink: &Sink<'_, '_>| match work.access {
            Access::Read => sink.wanted(),
            Access::Write => None,
        };
        self.ask_for_rows(limit(sink)).await?;
        loop {
            match self.wire.next(cancellation).await? {
                Message::BindComplete => {}
                Message::DataRow(body) if needs_rows => {
                    if let ControlFlow::Break(()) = sink.row(decode(&body, &types)?).await {
                        if work.access == Access::Read {
                            return Ok(());
                        }
                        needs_rows = false;
                    }
                }
                Message::DataRow(_) => {}
                Message::PortalSuspended => self.ask_for_rows(limit(sink)).await?,
                Message::CommandComplete(body) => {
                    if let Some(count) = affected(&body)? {
                        sink.affected(count).await;
                    }
                    return Ok(());
                }
                Message::EmptyQueryResponse => return Ok(()),
                Message::CopyInResponse(_) => {
                    let reason = "Yorozu has no data for COPY FROM STDIN.";
                    encoded(frontend::copy_fail(reason, &mut self.wire.output))?;
                    self.wire.send().await?;
                }
                // Yorozu shows rows, so it skips the lines of COPY TO STDOUT.
                Message::CopyOutResponse(_) | Message::CopyData(_) | Message::CopyDone => {}
                _ => return Err(unexpected()),
            }
        }
    }

    /// Prepares the execution of the statement with this name.
    fn bind(&mut self, name: &str) -> Result<(), Error> {
        frontend::bind(
            name,
            name,
            [],
            std::iter::empty::<()>(),
            |(), _| Ok(postgres_protocol::IsNull::Yes),
            [TEXT_FORMAT],
            &mut self.wire.output,
        )
        .map_err(|_| Error::NotPossible("The statement is too long.".to_owned()))
    }

    /// Requests this number of rows, or all rows.
    async fn ask_for_rows(&mut self, count: Option<usize>) -> Result<(), Error> {
        // The server sends all rows if the number is 0.
        let count = count
            .and_then(|count| i32::try_from(count).ok())
            .unwrap_or(0);
        encoded(frontend::execute("", count, &mut self.wire.output))?;
        frontend::flush(&mut self.wire.output);
        self.wire.send().await
    }

    /// Returns the types of the fields. Asks the server for new types.
    async fn types(
        &mut self,
        fields: &[Field],
        cancellation: &mut Cancellation<'_>,
    ) -> Result<Vec<Type>, Error> {
        let missing: Vec<String> = fields
            .iter()
            .filter(|field| !self.types.contains_key(&field.key))
            .map(|field| format!("({}::oid, ({})::int4)", field.key.0, field.key.1))
            .collect();
        if !missing.is_empty() {
            self.look_up(&missing.join(", "), cancellation).await?;
        }
        let unknown = Type {
            name: "unknown".to_owned(),
            kind: Kind::Other,
            element: Kind::Other,
        };
        Ok(fields
            .iter()
            .map(|field| self.types.get(&field.key).unwrap_or(&unknown).clone())
            .collect())
    }

    /// Reads the names of types while the statement of the user is open.
    async fn look_up(
        &mut self,
        keys: &str,
        cancellation: &mut Cancellation<'_>,
    ) -> Result<(), Error> {
        let text = format!(
            "SELECT DISTINCT key.id, key.modifier, pg_catalog.format_type(key.id, key.modifier), \
             CASE WHEN type.typcategory = 'A' AND element.typdelim = ',' THEN element.oid END \
             FROM (VALUES {keys}) AS key (id, modifier) \
             JOIN pg_catalog.pg_type AS type ON type.oid = key.id \
             LEFT JOIN pg_catalog.pg_type AS element ON element.oid = type.typelem"
        );
        let output = &mut self.wire.output;
        encoded(frontend::parse(LOOKUP, &text, [], output))?;
        self.bind(LOOKUP)?;
        let output = &mut self.wire.output;
        encoded(frontend::execute(LOOKUP, 0, output))?;
        encoded(frontend::close(PORTAL, LOOKUP, output))?;
        encoded(frontend::close(STATEMENT, LOOKUP, output))?;
        frontend::flush(output);
        self.wire.send().await?;
        let mut open = 2;
        while open > 0 {
            match self.wire.next(cancellation).await? {
                Message::DataRow(body) => {
                    let texts = texts(&body)?;
                    let [Some(id), Some(modifier), Some(name), element] = texts.as_slice() else {
                        return Err(unexpected());
                    };
                    let id = id.parse().map_err(|_| unexpected())?;
                    let modifier = modifier.parse().map_err(|_| unexpected())?;
                    let element = element.as_ref().and_then(|element| element.parse().ok());
                    let item = Type {
                        name: name.clone(),
                        kind: element.map_or_else(|| kind(id), |_| Kind::Array),
                        element: element.map_or(Kind::Other, kind),
                    };
                    self.types.insert((id, modifier), item);
                }
                Message::CloseComplete => open -= 1,
                _ => {}
            }
        }
        Ok(())
    }
}

/// A column in the description of a result.
struct Field {
    name: String,
    key: (Oid, i32),
}

fn fields(body: &RowDescriptionBody) -> Result<Vec<Field>, Error> {
    body.fields()
        .map(|field| {
            Ok(Field {
                name: field.name().to_owned(),
                key: (field.type_oid(), field.type_modifier()),
            })
        })
        .collect()
        .map_err(|error| lost(&error))
}

fn texts(body: &DataRowBody) -> Result<Vec<Option<String>>, Error> {
    let buffer = body.buffer();
    body.ranges()
        .map(|range| Ok(range.map(|range| String::from_utf8_lossy(&buffer[range]).into_owned())))
        .collect()
        .map_err(|error| lost(&error))
}

fn decode(body: &DataRowBody, types: &[Type]) -> Result<Row, Error> {
    let texts = texts(body)?;
    Ok(texts
        .into_iter()
        .zip(types)
        .map(|(text, item)| match text {
            None => Value::Null,
            Some(text) => decode_text(text, item),
        })
        .collect())
}

fn decode_text(text: String, item: &Type) -> Value {
    let value = match item.kind {
        Kind::Text | Kind::Other => return Value::Text(text),
        Kind::Array => array::parse(&text, &|element| {
            Value::decode(item.element, element).unwrap_or_else(|| Value::Text(element.to_owned()))
        }),
        kind => Value::decode(kind, &text),
    };
    value.unwrap_or(Value::Text(text))
}

/// Returns the number of changed rows of a summary such as `INSERT 0 5`.
fn affected(body: &CommandCompleteBody) -> Result<Option<u64>, Error> {
    let tag = body.tag().map_err(|error| lost(&error))?;
    let is_change = ["INSERT", "UPDATE", "DELETE", "MERGE", "COPY"]
        .iter()
        .any(|command| tag.starts_with(command));
    Ok(tag
        .rsplit(' ')
        .next()
        .filter(|_| is_change)
        .and_then(|count| count.parse().ok()))
}

/// Returns the kind of a type that every server contains.
pub(crate) fn kind(id: Oid) -> Kind {
    match id {
        16 => Kind::Bool,
        // int8, int2, int4, and oid.
        20 | 21 | 23 | 26 => Kind::Integer,
        1700 => Kind::Decimal,
        700 => Kind::Float,
        701 => Kind::Double,
        17 => Kind::Bytes,
        // json and jsonb.
        114 | 3802 => Kind::Json,
        2950 => Kind::Uuid,
        // date, time, timestamp, timestamptz, and timetz.
        1082 | 1083 | 1114 | 1184 | 1266 => Kind::DateTime,
        // char, name, text, bpchar, and varchar.
        18 | 19 | 25 | 1042 | 1043 => Kind::Text,
        _ => Kind::Other,
    }
}
