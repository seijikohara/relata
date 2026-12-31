//! The connection to MySQL, MariaDB, and Aurora MySQL.

use std::{
    ops::ControlFlow,
    pin::{Pin, pin},
    sync::Arc,
    time::{Duration, Instant},
};

use mysql_async::{
    BinaryProtocol, Column as WireColumn, Conn, OptsBuilder, QueryResult, SslOpts, TextProtocol,
    Value as WireValue,
    consts::{ColumnFlags, ColumnType, StatusFlags},
    prelude::{Protocol, Queryable as _},
};
use rustls::pki_types::CertificateDer;
use secrecy::{ExposeSecret as _, SecretString};
use tokio::{
    select,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    Access, Column, Engine, Error, Kind, Notice, Server, ServerError, ServerInfo, Target, Tls,
    Value,
    connection::{Connector, KEEPALIVE_TIME},
    link::{CANCEL_TIMEOUT, Link, Sink, Work},
    tls,
};

/// The codes for a rejected sign-in.
const ACCESS_DENIED: [u16; 3] = [1044, 1045, 1698];
/// The code for a statement that `KILL QUERY` ended.
const INTERRUPTED: u16 = 1317;
/// The code for a change in a read-only transaction. The plan of a change needs
/// the same permission as the change.
const READ_ONLY: u16 = 1792;
/// The code for a statement that the binary protocol does not support.
const NOT_PREPARABLE: u16 = 1295;
/// The character set of a column that contains bytes instead of text.
const BINARY_CHARSET: u16 = 63;
/// The number of digits for a column without a fixed number of digits.
const DYNAMIC_DECIMALS: u8 = 31;
/// The first version of MySQL that explains a statement as a tree.
const FIRST_WITH_TREE: (u16, u16, u16) = (8, 0, 16);
/// The answer for a statement that has no tree.
const NO_TREE: &str = "<not executable";
/// The time until the link asks the server again to end a statement.
const KILL_INTERVAL: Duration = Duration::from_secs(1);
/// The time to read the rest of a result that the user does not need. The link
/// stops the statement on the server after this time.
const DRAIN_TIME: Duration = Duration::from_millis(200);

/// Reads the names of the server. A server returns only the variables that it
/// has. MySQL has `server_uuid`, MariaDB has `server_uid`, and Aurora has
/// `aurora_server_id`. An old version of MariaDB has only the last three names.
const IDENTITY: &str = "SHOW VARIABLES WHERE Variable_name IN ('server_uuid', 'server_uid', \
                        'aurora_server_id', 'hostname', 'port', 'server_id')";
/// Why Yorozu did not ask a server to end a statement.
const UNKNOWN_SERVER: &str =
    "Yorozu could not confirm that a new connection reaches the same server.";

/// A connection to a server of the MySQL family.
#[derive(Debug)]
pub(crate) struct MySqlLink {
    connector: Arc<Connector>,
    conn: Conn,
    info: ServerInfo,
    identity: Option<Identity>,
    is_in_transaction: bool,
    /// Whether the server rejects changes in this session.
    is_read_only: bool,
}

impl Link for MySqlLink {
    const ENGINE: Engine = Engine::MySql;

    async fn connect(
        connector: &Arc<Connector>,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let Target::MySql(server) = &connector.profile.target else {
            return Err(Error::Closed);
        };
        let address = connector.address(server, token)?;
        let options = options(server, address, password)?;
        let mut conn = Conn::new(options).await.map_err(|error| match error {
            mysql_async::Error::Server(error) if ACCESS_DENIED.contains(&error.code) => {
                Error::Authentication(error.message)
            }
            mysql_async::Error::Io(mysql_async::IoError::Tls(error)) => {
                Error::Tls(error.to_string())
            }
            mysql_async::Error::Io(mysql_async::IoError::Io(error)) if tls::is_cause(&error) => {
                Error::Tls(error.to_string())
            }
            mysql_async::Error::Driver(mysql_async::DriverError::CleartextPluginDisabled) => {
                Error::PlainPassword
            }
            mysql_async::Error::Driver(
                error @ mysql_async::DriverError::NoClientSslFlagFromServer,
            ) => Error::Tls(error.to_string()),
            error => match convert(error) {
                Error::ConnectionLost(reason) => connector.unreachable(reason),
                error => error,
            },
        })?;
        let row: Option<(String, Option<String>, u64)> = conn
            .query_first("SELECT VERSION(), DATABASE(), CONNECTION_ID()")
            .await
            .map_err(convert)?;
        let (version, database, id) = row.unwrap_or_default();
        let identity = Identity::read(&mut conn, id).await?;
        let is_mariadb = version.contains("MariaDB");
        Ok(Self {
            connector: connector.clone(),
            conn,
            info: ServerInfo {
                product: if is_mariadb { "MariaDB" } else { "MySQL" }.to_owned(),
                version,
                database,
            },
            identity,
            is_in_transaction: false,
            is_read_only: false,
        })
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
        self.set_read_only(work.is_read_only).await?;
        let running = Running {
            connector: &self.connector,
            id: self.conn.id(),
            identity: self.identity.as_ref(),
        };
        let result = {
            let mut end = pin!(statement(&mut self.conn, &running, work, sink));
            select! {
                biased;
                () = token.cancelled() => match stop(&running, end).await? {
                    // A change that ended before the cancellation is done.
                    Ok(()) if work.access == Access::Write => Ok(()),
                    Ok(()) => Err(Error::Canceled),
                    Err(error) if is_interrupted(&error) => Err(Error::Canceled),
                    Err(error) => Err(error),
                },
                result = &mut end => result,
            }
        };
        if matches!(&result, Err(error) if error.is_connection_lost()) {
            return result;
        }
        if result.is_err() {
            // An error message does not contain the state of the transaction. A
            // late `KILL QUERY` can also hit the next statement on MariaDB.
            let _ = self.conn.query_drop("DO 0").await;
            self.conn.ping().await.map_err(convert)?;
        }
        self.is_in_transaction = self.conn.last_ok_packet().is_some_and(|packet| {
            packet
                .status_flags()
                .contains(StatusFlags::SERVER_STATUS_IN_TRANS)
        });
        result
    }

    async fn explain(
        &mut self,
        work: &Work<'_>,
        token: &CancellationToken,
    ) -> Result<String, Error> {
        let has_tree =
            self.info.product == "MySQL" && self.conn.server_version() >= FIRST_WITH_TREE;
        if has_tree {
            let plan = self.plan("TREE", work, token).await?;
            if !plan.contains(NO_TREE) {
                return Ok(plan.trim_end().to_owned());
            }
        }
        self.plan("JSON", work, token).await
    }

    async fn ping(&mut self) -> Result<(), Error> {
        self.conn.ping().await.map_err(convert)
    }

    fn is_in_transaction(&self) -> bool {
        self.is_in_transaction
    }

    async fn close(self) {
        // The server notices the end of the connection in any case.
        let _ = self.conn.disconnect().await;
    }
}

impl MySqlLink {
    /// Reads the plan of a statement in one of the formats of the server.
    async fn plan(
        &mut self,
        format: &str,
        work: &Work<'_>,
        token: &CancellationToken,
    ) -> Result<String, Error> {
        let text = format!("EXPLAIN FORMAT={format} {}", work.text);
        let plan = Work {
            text: &text,
            ..*work
        };
        match self.fetch(&plan, token).await {
            Err(Error::Server(error)) if error.code == READ_ONLY.to_string() => {
                Err(Error::Protected)
            }
            result => Ok(result?.lines()),
        }
    }

    /// Allows or prevents changes in the next transactions of the session. Each
    /// statement is a transaction if no other transaction is open.
    ///
    /// A single read-only transaction would not be enough, because a statement
    /// such as DROP TABLE ends the transaction before it runs.
    ///
    /// A function of the user can allow changes again for the next statement, so
    /// the link always repeats the prevention.
    async fn set_read_only(&mut self, is_read_only: bool) -> Result<(), Error> {
        if is_read_only || self.is_read_only {
            let mode = if is_read_only { "ONLY" } else { "WRITE" };
            self.conn
                .query_drop(format!("SET SESSION TRANSACTION READ {mode}"))
                .await
                .map_err(convert)?;
            self.is_read_only = is_read_only;
        }
        Ok(())
    }
}

fn options(
    server: &Server,
    (host, port): (String, u16),
    password: Option<&SecretString>,
) -> Result<OptsBuilder, Error> {
    let options = OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(server.user.as_str()))
        .pass(password.map(|password| password.expose_secret().to_owned()))
        .db_name(server.database.as_deref())
        // The driver would replace TCP with the socket of a local server.
        .prefer_socket(false)
        .tcp_keepalive(Some(KEEPALIVE_TIME))
        // An update that sets the old value again counts as a found row.
        .client_found_rows(true);
    let tls = match &server.tls {
        Tls::Off => return Ok(options),
        // The driver needs one authority even if it accepts every certificate.
        Tls::Unverified => trusting(tls::authorities(None)?.into_iter().take(1))
            .with_danger_accept_invalid_certs(true),
        Tls::Verified { ca_file } => trusting(tls::authorities(ca_file.as_deref())?),
    };
    Ok(options
        // With a tunnel, the driver connects to another name.
        .ssl_opts(tls.with_danger_tls_hostname_override(Some(server.host.clone())))
        // The tokens of AWS need this plugin. It sends the password as it is.
        .enable_cleartext_plugin(server.tls.identifies_server()))
}

/// Returns options that trust only these authorities.
fn trusting(authorities: impl IntoIterator<Item = CertificateDer<'static>>) -> SslOpts {
    let certificates = authorities
        .into_iter()
        .map(|certificate| certificate.to_vec().into())
        .collect();
    SslOpts::default()
        .with_disable_built_in_roots(true)
        .with_root_certs(certificates)
}

/// The names of a server. Two servers behind one address have different names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity(Vec<(String, String)>);

impl Identity {
    /// Reads the names. Returns `None` if they do not belong to the number of the
    /// connection, because a proxy gave another number.
    async fn read(conn: &mut Conn, id: u64) -> Result<Option<Self>, Error> {
        let names: Vec<(String, String)> = conn.query(IDENTITY).await.map_err(convert)?;
        let has_name = names.iter().any(|(variable, name)| {
            !matches!(variable.as_str(), "port" | "server_id") && !name.is_empty()
        });
        Ok((has_name && id == u64::from(conn.id())).then_some(Self(names)))
    }
}

/// The connection of a running statement.
struct Running<'a> {
    connector: &'a Arc<Connector>,
    /// The number of the connection. Another server can have the same number.
    id: u32,
    identity: Option<&'a Identity>,
}

/// Ends the statement of another connection, and waits for its result.
async fn stop<T>(
    running: &Running<'_>,
    mut end: Pin<&mut impl Future<Output = T>>,
) -> Result<T, Error> {
    let start = Instant::now();
    loop {
        match timeout(CANCEL_TIMEOUT, kill(running)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(match error {
                    Error::CancelFailed(_) => error,
                    error => Error::CancelFailed(error.to_string()),
                });
            }
            Err(_) => {
                return Err(Error::CancelFailed(
                    "The server did not answer in time.".to_owned(),
                ));
            }
        }
        // The request has no effect if it arrives before the statement.
        if let Ok(result) = timeout(KILL_INTERVAL, end.as_mut()).await {
            return Ok(result);
        }
        if start.elapsed() > CANCEL_TIMEOUT {
            return Err(Error::CancelFailed(
                "The server did not end the statement in time.".to_owned(),
            ));
        }
    }
}

/// Ends the statement of another connection. The connection stays open. Sends
/// nothing if the new connection does not reach the same server for certain.
async fn kill(running: &Running<'_>) -> Result<(), Error> {
    let mut other: MySqlLink = running.connector.sign_in(&CancellationToken::new()).await?;
    let is_same = running.identity.is_some() && running.identity == other.identity.as_ref();
    let result = if is_same {
        let text = format!("KILL QUERY {}", running.id);
        other.conn.query_drop(text).await.map_err(convert)
    } else {
        Err(Error::CancelFailed(UNKNOWN_SERVER.to_owned()))
    };
    let _ = other.conn.disconnect().await;
    result
}

fn is_interrupted(error: &Error) -> bool {
    matches!(error, Error::Server(error) if error.code == INTERRUPTED.to_string())
}

async fn statement(
    conn: &mut Conn,
    running: &Running<'_>,
    work: &Work<'_>,
    sink: &mut Sink<'_, '_>,
) -> Result<(), Error> {
    // The binary protocol returns all digits of a single-precision number. It
    // also rejects a text with more than one statement.
    let prepared = match work.access {
        Access::Write => None,
        Access::Read => match conn.prep(work.text).await {
            Ok(prepared) => Some(prepared),
            Err(mysql_async::Error::Server(error)) if error.code == NOT_PREPARABLE => None,
            Err(error) => return Err(convert(error)),
        },
    };
    let is_complete = match prepared {
        Some(prepared) if prepared.num_params() > 0 => {
            return Err(Error::NotPossible(
                "The statement contains the placeholder “?”. Replace it with a value.".to_owned(),
            ));
        }
        Some(prepared) => {
            let result = conn.exec_iter(prepared, ()).await.map_err(convert)?;
            results::<BinaryProtocol>(result, running, work, sink).await?
        }
        None => {
            let result = conn.query_iter(work.text).await.map_err(convert)?;
            results::<TextProtocol>(result, running, work, sink).await?
        }
    };
    if is_complete {
        notices(conn, sink).await?;
    }
    Ok(())
}

/// Passes all results to the sink. Returns whether the statement ended without
/// an interruption.
async fn results<P: Protocol>(
    mut result: QueryResult<'_, '_, P>,
    running: &Running<'_>,
    work: &Work<'_>,
    sink: &mut Sink<'_, '_>,
) -> Result<bool, Error> {
    while let Some(columns) = result.columns() {
        if columns.is_empty() {
            sink.affected(result.affected_rows()).await;
            result.next().await.map_err(convert)?;
            continue;
        }
        sink.columns(columns.iter().map(describe).collect()).await;
        while let Some(row) = result.next().await.map_err(convert)? {
            let values = row.unwrap_raw().into_iter().zip(columns.iter());
            let row = values
                .map(|(value, column)| decode(value.unwrap_or(WireValue::NULL), column))
                .collect();
            if let ControlFlow::Break(()) = sink.row(row).await {
                return drain(result, running, work).await;
            }
        }
    }
    Ok(true)
}

/// Reads the rest of the results, or ends the statement on the server.
async fn drain<P: Protocol>(
    result: QueryResult<'_, '_, P>,
    running: &Running<'_>,
    work: &Work<'_>,
) -> Result<bool, Error> {
    let mut rest = pin!(result.drop_result());
    if work.access == Access::Write {
        // An interruption would discard the change.
        return rest.await.map(|()| true).map_err(convert);
    }
    select! {
        // The rest can always be ready, so the timer must be the first branch.
        biased;
        () = sleep(DRAIN_TIME) => {}
        result = &mut rest => return result.map(|()| true).map_err(convert),
    }
    match stop(running, rest).await?.map_err(convert) {
        Err(error) if is_interrupted(&error) => Ok(false),
        result => result.map(|()| false),
    }
}

/// Passes the summary and the warnings of the last statement to the sink.
async fn notices(conn: &mut Conn, sink: &mut Sink<'_, '_>) -> Result<(), Error> {
    if matches!(sink, Sink::Collect(_)) {
        return Ok(());
    }
    let info = conn.info().into_owned();
    if !info.is_empty() {
        sink.notice(Notice {
            is_warning: false,
            text: info,
        })
        .await;
    }
    if conn.get_warnings() == 0 {
        return Ok(());
    }
    let warnings: Vec<(String, u32, String)> =
        conn.query("SHOW WARNINGS").await.map_err(convert)?;
    for (level, code, message) in warnings {
        sink.notice(Notice {
            is_warning: level != "Note",
            text: format!("{message} ({code})"),
        })
        .await;
    }
    Ok(())
}

fn convert(error: mysql_async::Error) -> Error {
    match error {
        mysql_async::Error::Server(error) => Error::Server(ServerError {
            code: error.code.to_string(),
            message: error.message,
            ..ServerError::default()
        }),
        mysql_async::Error::Io(error) => Error::ConnectionLost(error.to_string()),
        error => Error::ConnectionLost(error.to_string()),
    }
}

fn describe(column: &WireColumn) -> Column {
    let is_unsigned = column.flags().contains(ColumnFlags::UNSIGNED_FLAG);
    let is_binary = column.character_set() == BINARY_CHARSET;
    let (name, kind) = match column.column_type() {
        ColumnType::MYSQL_TYPE_TINY => ("tinyint", Kind::Integer),
        ColumnType::MYSQL_TYPE_SHORT => ("smallint", Kind::Integer),
        ColumnType::MYSQL_TYPE_INT24 => ("mediumint", Kind::Integer),
        ColumnType::MYSQL_TYPE_LONG => ("int", Kind::Integer),
        ColumnType::MYSQL_TYPE_LONGLONG => ("bigint", Kind::Integer),
        ColumnType::MYSQL_TYPE_YEAR => ("year", Kind::Integer),
        ColumnType::MYSQL_TYPE_BIT => ("bit", Kind::Integer),
        ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL => {
            ("decimal", Kind::Decimal)
        }
        ColumnType::MYSQL_TYPE_FLOAT => ("float", Kind::Float),
        ColumnType::MYSQL_TYPE_DOUBLE => ("double", Kind::Double),
        ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => ("date", Kind::DateTime),
        ColumnType::MYSQL_TYPE_TIME | ColumnType::MYSQL_TYPE_TIME2 => ("time", Kind::DateTime),
        ColumnType::MYSQL_TYPE_DATETIME | ColumnType::MYSQL_TYPE_DATETIME2 => {
            ("datetime", Kind::DateTime)
        }
        ColumnType::MYSQL_TYPE_TIMESTAMP | ColumnType::MYSQL_TYPE_TIMESTAMP2 => {
            ("timestamp", Kind::DateTime)
        }
        ColumnType::MYSQL_TYPE_JSON => ("json", Kind::Json),
        ColumnType::MYSQL_TYPE_GEOMETRY => ("geometry", Kind::Bytes),
        ColumnType::MYSQL_TYPE_VECTOR => ("vector", Kind::Bytes),
        ColumnType::MYSQL_TYPE_NULL => ("null", Kind::Other),
        ColumnType::MYSQL_TYPE_TINY_BLOB
        | ColumnType::MYSQL_TYPE_BLOB
        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
        | ColumnType::MYSQL_TYPE_LONG_BLOB
            if is_binary =>
        {
            ("blob", Kind::Bytes)
        }
        ColumnType::MYSQL_TYPE_TINY_BLOB
        | ColumnType::MYSQL_TYPE_BLOB
        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
        | ColumnType::MYSQL_TYPE_LONG_BLOB => ("text", Kind::Text),
        _ if column.flags().contains(ColumnFlags::ENUM_FLAG) => ("enum", Kind::Text),
        _ if column.flags().contains(ColumnFlags::SET_FLAG) => ("set", Kind::Text),
        ColumnType::MYSQL_TYPE_STRING if is_binary => ("binary", Kind::Bytes),
        ColumnType::MYSQL_TYPE_STRING => ("char", Kind::Text),
        _ if is_binary => ("varbinary", Kind::Bytes),
        _ => ("varchar", Kind::Text),
    };
    let has_sign = !matches!(name, "year" | "bit" | "timestamp" | "null");
    let is_number = matches!(
        kind,
        Kind::Integer | Kind::Decimal | Kind::Float | Kind::Double
    );
    Column {
        name: column.name_str().into_owned(),
        type_name: if is_unsigned && is_number && has_sign {
            format!("{name} unsigned")
        } else {
            name.to_owned()
        },
        kind,
    }
}

fn decode(value: WireValue, column: &WireColumn) -> Value {
    match value {
        WireValue::NULL => Value::Null,
        WireValue::Int(value) => Value::Integer(value.into()),
        WireValue::UInt(value) => Value::Integer(value.into()),
        WireValue::Float(value) => Value::Float(value),
        WireValue::Double(value) => Value::Double(value),
        WireValue::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            Value::DateTime(match column.column_type() {
                ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => date,
                _ => format!(
                    "{date} {hour:02}:{minute:02}:{second:02}{}",
                    fraction(micros, column.decimals())
                ),
            })
        }
        WireValue::Time(is_negative, days, hours, minute, second, micros) => {
            Value::DateTime(format!(
                "{}{:02}:{minute:02}:{second:02}{}",
                if is_negative { "-" } else { "" },
                days * 24 + u32::from(hours),
                fraction(micros, column.decimals())
            ))
        }
        WireValue::Bytes(bytes) => decode_bytes(bytes, column),
    }
}

/// Writes the digits after the second, such as `.120` for three digits.
fn fraction(micros: u32, digits: u8) -> String {
    let all = format!("{micros:06}");
    match digits {
        0 => String::new(),
        DYNAMIC_DECIMALS.. if micros == 0 => String::new(),
        digits => format!(".{}", all.get(..digits.into()).unwrap_or(&all)),
    }
}

fn decode_bytes(bytes: Vec<u8>, column: &WireColumn) -> Value {
    if column.column_type() == ColumnType::MYSQL_TYPE_BIT {
        // A bit field has up to 8 bytes.
        let value = bytes
            .iter()
            .fold(0, |value, byte| value << 8 | i128::from(*byte));
        return Value::Integer(value);
    }
    let kind = describe(column).kind;
    if kind == Kind::Bytes {
        return Value::Bytes(bytes);
    }
    match String::from_utf8(bytes) {
        Ok(text) => Value::decode(kind, &text).unwrap_or(Value::Text(text)),
        // The server converts every text to UTF-8, so other bytes are no text.
        Err(error) => Value::Bytes(error.into_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_checked_server_can_ask_for_a_plain_password() {
        let accepts = |tls| {
            let server = Server {
                host: "localhost".to_owned(),
                port: 3306,
                user: "yorozu".to_owned(),
                database: None,
                tls,
                tunnel: None,
            };
            let address = (server.host.clone(), server.port);
            let options = options(&server, address, None).unwrap();
            mysql_async::Opts::from(options).enable_cleartext_plugin()
        };
        assert!(accepts(Tls::Verified { ca_file: None }));
        assert!(!accepts(Tls::Unverified));
        assert!(!accepts(Tls::Off));
    }

    fn column(column_type: ColumnType) -> WireColumn {
        WireColumn::new(column_type)
    }

    #[test]
    fn a_time_keeps_its_digits() {
        let time = |digits, micros| {
            let column = column(ColumnType::MYSQL_TYPE_DATETIME).with_decimals(digits);
            decode(WireValue::Date(2026, 12, 31, 8, 5, 9, micros), &column).to_string()
        };
        assert_eq!(time(0, 0), "2026-12-31 08:05:09");
        assert_eq!(time(6, 0), "2026-12-31 08:05:09.000000");
        assert_eq!(time(6, 120), "2026-12-31 08:05:09.000120");
        assert_eq!(time(3, 120_000), "2026-12-31 08:05:09.120");
        assert_eq!(time(DYNAMIC_DECIMALS, 5), "2026-12-31 08:05:09.000005");
        assert_eq!(time(DYNAMIC_DECIMALS, 0), "2026-12-31 08:05:09");
    }

    #[test]
    fn a_duration_can_be_longer_than_a_day() {
        let column = column(ColumnType::MYSQL_TYPE_TIME).with_decimals(0);
        let value = decode(WireValue::Time(true, 34, 22, 59, 59, 0), &column);
        assert_eq!(value, Value::DateTime("-838:59:59".to_owned()));
    }

    #[test]
    fn a_bit_field_is_a_number() {
        let column = column(ColumnType::MYSQL_TYPE_BIT);
        assert_eq!(
            decode(WireValue::Bytes(vec![1, 2]), &column),
            Value::Integer(258)
        );
    }

    #[test]
    fn bytes_and_texts_differ_by_the_character_set() {
        let bytes = WireValue::Bytes(b"abc".to_vec());
        let text = column(ColumnType::MYSQL_TYPE_VAR_STRING).with_character_set(45);
        assert_eq!(decode(bytes.clone(), &text), Value::Text("abc".to_owned()));
        let binary = text.with_character_set(BINARY_CHARSET);
        assert_eq!(decode(bytes, &binary), Value::Bytes(b"abc".to_vec()));
    }
}
