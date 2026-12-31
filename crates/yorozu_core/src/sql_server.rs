//! The connection to Microsoft SQL Server.

use std::{fmt, fs, ops::ControlFlow, sync::Arc};

use futures_util::TryStreamExt as _;
use jiff::{Span, civil};
use secrecy::{ExposeSecret as _, SecretString};
use tiberius::{
    AuthMethod, Client, ColumnData, ColumnType, Config, EncryptionLevel, QueryItem,
    numeric::Numeric, time,
};
use tokio::{net::TcpStream, select, time::timeout};
use tokio_util::{
    compat::{Compat, TokioAsyncWriteCompatExt as _},
    sync::CancellationToken,
};

use crate::{
    Access, Column, Engine, Error, Kind, Server, ServerError, ServerInfo, Target, Tls, Value,
    connection::Connector,
    link::{CANCEL_TIMEOUT, Link, Sink, Work},
};

/// The code for a rejected sign-in.
const LOGIN_FAILED: u32 = 18456;
/// The server closes the connection after an error with this severity.
const FATAL_CLASS: u8 = 20;
/// The first day of the types `datetime` and `smalldatetime`.
const FIRST_DATETIME: civil::Date = civil::date(1900, 1, 1);
/// The first day of the newer types.
const FIRST_DATE: civil::Date = civil::date(1, 1, 1);
/// The number of digits after the second in the type `datetime`.
const DATETIME_DIGITS: u8 = 3;
/// Reads the number of changed rows of the previous statement first, because
/// every statement changes this number.
const STATE: &str = "SELECT ROWCOUNT_BIG(), @@TRANCOUNT";

/// A connection to SQL Server.
pub(crate) struct SqlServerLink {
    client: Client<Compat<TcpStream>>,
    info: ServerInfo,
    is_in_transaction: bool,
}

impl fmt::Debug for SqlServerLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SqlServerLink")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl Link for SqlServerLink {
    const ENGINE: Engine = Engine::SqlServer;

    async fn connect(
        connector: &Arc<Connector>,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let Target::SqlServer(server) = &connector.profile.target else {
            return Err(Error::Closed);
        };
        let config = config(server, password)?;
        let stream = connector.open_stream(server, token).await?;
        let client = Client::connect(config, stream.compat_write())
            .await
            .map_err(|error| match error {
                tiberius::error::Error::Server(error) if error.code() == LOGIN_FAILED => {
                    Error::Authentication(error.message().to_owned())
                }
                error => convert(error),
            })?;
        let mut link = Self {
            client,
            info: ServerInfo {
                product: "SQL Server".to_owned(),
                version: String::new(),
                database: None,
            },
            is_in_transaction: false,
        };
        let version = "SELECT CAST(SERVERPROPERTY('ProductVersion') AS nvarchar(128)), DB_NAME()";
        let answer = link.fetch(&Work::read(version), token).await?;
        if let Some([version, database]) = answer.rows.first().map(Vec::as_slice) {
            link.info.version = version.to_string();
            link.info.database = Some(database.to_string());
        }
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
        if work.is_read_only {
            self.command("BEGIN TRANSACTION").await?;
        }
        let end = select! {
            biased;
            () = token.cancelled() => Err(Error::Canceled),
            end = batch(&mut self.client, work, sink) => end,
        };
        let result = match end {
            Ok(ControlFlow::Continue(())) => Ok(()),
            // The user needs no more rows.
            Ok(ControlFlow::Break(())) => self.stop().await,
            Err(Error::Canceled) => {
                self.stop().await?;
                Err(Error::Canceled)
            }
            Err(error) if error.is_connection_lost() => return Err(error),
            Err(error) => Err(error),
        };
        if matches!(&result, Err(error) if error.is_connection_lost()) {
            return result;
        }
        let affected = self.read_state().await?;
        if work.is_read_only && self.is_in_transaction {
            // SQL Server has no read-only transactions, so the server discards
            // the changes that the statement made in spite of its appearance.
            self.command("ROLLBACK TRANSACTION").await?;
            self.is_in_transaction = false;
        }
        if result.is_ok() && work.access == Access::Write {
            sink.affected(affected).await;
        }
        result
    }

    async fn explain(
        &mut self,
        work: &Work<'_>,
        token: &CancellationToken,
    ) -> Result<String, Error> {
        // The server only compiles the statement, and its functions cannot change
        // data. The setting is therefore enough for a protected connection.
        self.command("SET SHOWPLAN_TEXT ON").await?;
        let mut answer = crate::link::Answer::default();
        let result = {
            let mut sink = Sink::Collect(&mut answer);
            select! {
                biased;
                () = token.cancelled() => Err(Error::Canceled),
                result = batch(&mut self.client, work, &mut sink) => result.map(drop),
            }
        };
        if matches!(result, Err(Error::Canceled)) {
            self.stop().await?;
        }
        if matches!(&result, Err(error) if error.is_connection_lost()) {
            return Err(result.err().unwrap_or(Error::Closed));
        }
        self.command("SET SHOWPLAN_TEXT OFF").await?;
        // The first result repeats the statement. The last result is the plan.
        result.map(|()| answer.lines())
    }

    async fn ping(&mut self) -> Result<(), Error> {
        self.command("SELECT 1").await
    }

    fn is_in_transaction(&self) -> bool {
        self.is_in_transaction
    }

    async fn close(self) {
        // The server notices the end of the connection in any case.
        let _ = self.client.close().await;
    }
}

impl SqlServerLink {
    /// Runs a statement of this module, and ignores its result.
    async fn command(&mut self, text: &str) -> Result<(), Error> {
        let stream = self.client.simple_query(text).await.map_err(convert)?;
        stream.into_results().await.map(drop).map_err(convert)
    }

    /// Ends the running statement on the server.
    async fn stop(&mut self) -> Result<(), Error> {
        match timeout(CANCEL_TIMEOUT, self.client.cancel_query()).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(Error::CancelFailed(error.to_string())),
            Err(_) => Err(Error::CancelFailed(
                "The server did not end the statement in time.".to_owned(),
            )),
        }
    }

    /// Reads the state of the transaction. Returns the number of rows that the
    /// previous statement changed.
    async fn read_state(&mut self) -> Result<u64, Error> {
        let stream = self.client.simple_query(STATE).await.map_err(convert)?;
        let row = stream.into_row().await.map_err(convert)?;
        let affected: Option<i64> = row.as_ref().and_then(|row| row.get(0));
        let depth: Option<i32> = row.as_ref().and_then(|row| row.get(1));
        self.is_in_transaction = depth.unwrap_or(0) > 0;
        Ok(affected
            .and_then(|count| count.try_into().ok())
            .unwrap_or(0))
    }
}

fn config(server: &Server, password: Option<&SecretString>) -> Result<Config, Error> {
    let mut config = Config::new();
    config.host(&server.host);
    config.port(server.port);
    config.application_name("Yorozu");
    if let Some(database) = &server.database {
        config.database(database);
    }
    config.authentication(AuthMethod::sql_server(
        &server.user,
        password.map_or("", |password| password.expose_secret()),
    ));
    match &server.tls {
        Tls::Off => {
            // The driver still encrypts the sign-in, so the password is safe
            // from a passive listener.
            config.encryption(EncryptionLevel::Off);
            config.trust_cert();
        }
        Tls::Unverified => {
            config.encryption(EncryptionLevel::Required);
            config.trust_cert();
        }
        Tls::Verified { ca_file } => {
            config.encryption(EncryptionLevel::Required);
            if let Some(file) = ca_file {
                let bundle = fs::read(file).map_err(|error| {
                    Error::Tls(format!("Cannot read {}: {error}", file.display()))
                })?;
                config.trust_cert_ca_bundle(bundle);
            }
        }
    }
    Ok(config)
}

/// Passes all results of a statement to the sink. Returns whether the user
/// needs no more rows.
async fn batch(
    client: &mut Client<Compat<TcpStream>>,
    work: &Work<'_>,
    sink: &mut Sink<'_, '_>,
) -> Result<ControlFlow<()>, Error> {
    let mut stream = client.simple_query(work.text).await.map_err(convert)?;
    let mut types = Vec::new();
    let mut needs_rows = true;
    while let Some(item) = stream.try_next().await.map_err(convert)? {
        match item {
            QueryItem::Metadata(metadata) if needs_rows => {
                types = metadata
                    .columns()
                    .iter()
                    .map(tiberius::Column::column_type)
                    .collect();
                sink.columns(metadata.columns().iter().map(describe).collect())
                    .await;
            }
            QueryItem::Row(row) if needs_rows => {
                let values = row
                    .cells()
                    .zip(&types)
                    .map(|((_, value), column_type)| decode(value, *column_type))
                    .collect::<Result<_, _>>()?;
                if let ControlFlow::Break(()) = sink.row(values).await {
                    if work.access == Access::Read {
                        return Ok(ControlFlow::Break(()));
                    }
                    // An interruption would discard the change.
                    needs_rows = false;
                }
            }
            _ => {}
        }
    }
    Ok(ControlFlow::Continue(()))
}

fn convert(error: tiberius::error::Error) -> Error {
    match error {
        tiberius::error::Error::Server(error) if error.class() >= FATAL_CLASS => {
            Error::ConnectionLost(error.message().to_owned())
        }
        tiberius::error::Error::Server(error) => Error::Server(ServerError {
            code: error.code().to_string(),
            message: error.message().to_owned(),
            detail: (!error.procedure().is_empty())
                .then(|| format!("Procedure: {}", error.procedure())),
            line: usize::try_from(error.line())
                .ok()
                .and_then(|line| line.checked_sub(1)),
            ..ServerError::default()
        }),
        tiberius::error::Error::Tls(reason) => Error::Tls(reason),
        error => Error::ConnectionLost(error.to_string()),
    }
}

fn describe(column: &tiberius::Column) -> Column {
    let (type_name, kind) = match column.column_type() {
        ColumnType::Null => ("null", Kind::Other),
        ColumnType::Bit | ColumnType::Bitn => ("bit", Kind::Bool),
        ColumnType::Int1 => ("tinyint", Kind::Integer),
        ColumnType::Int2 => ("smallint", Kind::Integer),
        ColumnType::Int4 | ColumnType::Intn => ("int", Kind::Integer),
        ColumnType::Int8 => ("bigint", Kind::Integer),
        ColumnType::Float4 => ("real", Kind::Float),
        ColumnType::Float8 | ColumnType::Floatn => ("float", Kind::Double),
        ColumnType::Money => ("money", Kind::Decimal),
        ColumnType::Money4 => ("smallmoney", Kind::Decimal),
        ColumnType::Decimaln => ("decimal", Kind::Decimal),
        ColumnType::Numericn => ("numeric", Kind::Decimal),
        ColumnType::Datetime4 => ("smalldatetime", Kind::DateTime),
        ColumnType::Datetime | ColumnType::Datetimen => ("datetime", Kind::DateTime),
        ColumnType::Daten => ("date", Kind::DateTime),
        ColumnType::Timen => ("time", Kind::DateTime),
        ColumnType::Datetime2 => ("datetime2", Kind::DateTime),
        ColumnType::DatetimeOffsetn => ("datetimeoffset", Kind::DateTime),
        ColumnType::Guid => ("uniqueidentifier", Kind::Uuid),
        ColumnType::BigVarBin => ("varbinary", Kind::Bytes),
        ColumnType::BigBinary => ("binary", Kind::Bytes),
        ColumnType::Image => ("image", Kind::Bytes),
        ColumnType::Udt => ("udt", Kind::Bytes),
        ColumnType::BigVarChar => ("varchar", Kind::Text),
        ColumnType::BigChar => ("char", Kind::Text),
        ColumnType::NVarchar => ("nvarchar", Kind::Text),
        ColumnType::NChar => ("nchar", Kind::Text),
        ColumnType::Text => ("text", Kind::Text),
        ColumnType::NText => ("ntext", Kind::Text),
        ColumnType::Xml => ("xml", Kind::Text),
        ColumnType::SSVariant => ("sql_variant", Kind::Other),
    };
    Column {
        name: column.name().to_owned(),
        type_name: type_name.to_owned(),
        kind,
    }
}

fn decode(value: &ColumnData<'_>, column_type: ColumnType) -> Result<Value, Error> {
    let is_money = matches!(column_type, ColumnType::Money | ColumnType::Money4);
    let value = match value {
        ColumnData::Bit(value) => value.map(Value::Bool),
        ColumnData::U8(value) => value.map(|value| Value::Integer(value.into())),
        ColumnData::I16(value) => value.map(|value| Value::Integer(value.into())),
        ColumnData::I32(value) => value.map(|value| Value::Integer(value.into())),
        ColumnData::I64(value) => value.map(|value| Value::Integer(value.into())),
        ColumnData::F32(value) => value.map(Value::Float),
        // The driver reads money as a floating-point number.
        ColumnData::F64(value) if is_money => {
            value.map(|value| Value::Decimal(format!("{value:.4}")))
        }
        ColumnData::F64(value) => value.map(Value::Double),
        ColumnData::Numeric(value) => value.map(|value| Value::Decimal(decimal(value))),
        ColumnData::String(text) => text.as_ref().map(|text| Value::Text(text.to_string())),
        ColumnData::Xml(text) => text.as_ref().map(|text| Value::Text(text.to_string())),
        ColumnData::Guid(value) => value.map(|value| Value::Uuid(value.to_string())),
        ColumnData::Binary(bytes) => bytes.as_ref().map(|bytes| Value::Bytes(bytes.to_vec())),
        ColumnData::DateTime(value) => value.map(datetime).transpose()?,
        ColumnData::SmallDateTime(value) => value.map(small_datetime).transpose()?,
        ColumnData::Date(value) => value
            .map(|value| {
                let day = day(FIRST_DATE, value.days().into())?;
                Ok(Value::DateTime(day.to_string()))
            })
            .transpose()?,
        ColumnData::Time(value) => {
            value.map(|value| Value::DateTime(time_of_day(value.increments(), value.scale())))
        }
        ColumnData::DateTime2(value) => value
            .map(|value| datetime2(value, 0).map(Value::DateTime))
            .transpose()?,
        ColumnData::DateTimeOffset(value) => value.map(datetime_offset).transpose()?,
    };
    Ok(value.unwrap_or(Value::Null))
}

/// Writes a number with all digits after the decimal point.
fn decimal(value: Numeric) -> String {
    let scale = usize::from(value.scale());
    let sign = if value.value() < 0 { "-" } else { "" };
    let digits = format!("{:0>1$}", value.value().unsigned_abs(), scale + 1);
    let (whole, fraction) = digits.split_at(digits.len() - scale);
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

fn day(first: civil::Date, days: i64) -> Result<civil::Date, Error> {
    Span::new()
        .try_days(days)
        .and_then(|span| first.checked_add(span))
        .map_err(|error| Error::ConnectionLost(error.to_string()))
}

fn datetime(value: time::DateTime) -> Result<Value, Error> {
    let day = day(FIRST_DATETIME, value.days().into())?;
    // The unit is 1/300 of a second. SQL Server rounds it to milliseconds.
    let milliseconds = (u64::from(value.seconds_fragments()) * 10 + 1) / 3;
    let time = time_of_day(milliseconds, DATETIME_DIGITS);
    Ok(Value::DateTime(format!("{day} {time}")))
}

fn small_datetime(value: time::SmallDateTime) -> Result<Value, Error> {
    let day = day(FIRST_DATETIME, value.days().into())?;
    // The unit is a minute in spite of the name in the driver.
    let time = time_of_day(u64::from(value.seconds_fragments()) * 60, 0);
    Ok(Value::DateTime(format!("{day} {time}")))
}

/// Writes a date and a time that is `offset` minutes later than the value.
fn datetime2(value: time::DateTime2, offset: i16) -> Result<String, Error> {
    let scale = value.time().scale();
    let per_day = 24 * 60 * 60 * 10_i64.pow(scale.into());
    let shift = i64::from(offset) * 60 * 10_i64.pow(scale.into());
    let increments = i64::try_from(value.time().increments()).unwrap_or(0) + shift;
    let day = day(
        FIRST_DATE,
        i64::from(value.date().days()) + increments.div_euclid(per_day),
    )?;
    let time = time_of_day(increments.rem_euclid(per_day).unsigned_abs(), scale);
    Ok(format!("{day} {time}"))
}

/// Writes the local time. The server sends the time in UTC.
fn datetime_offset(value: time::DateTimeOffset) -> Result<Value, Error> {
    let offset = value.offset();
    let local = datetime2(value.datetime2(), offset)?;
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.unsigned_abs();
    Ok(Value::DateTime(format!(
        "{local} {sign}{:02}:{:02}",
        minutes / 60,
        minutes % 60
    )))
}

/// Writes the time since midnight. The unit of `increments` has `scale` digits
/// after the second.
fn time_of_day(increments: u64, scale: u8) -> String {
    let unit = 10_u64.pow(scale.into());
    let (seconds, fraction) = (increments / unit, increments % unit);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let mut text = format!("{hour:02}:{minute:02}:{second:02}");
    if scale > 0 {
        text.push_str(&format!(".{fraction:0>0$}", usize::from(scale)));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: ColumnData<'_>) -> String {
        decode(&value, ColumnType::Null).unwrap().to_string()
    }

    #[test]
    fn a_decimal_keeps_its_digits() {
        let text = |value, scale| decimal(Numeric::new_with_scale(value, scale));
        assert_eq!(text(12_345, 2), "123.45");
        assert_eq!(text(-5, 3), "-0.005");
        assert_eq!(text(0, 2), "0.00");
        assert_eq!(text(42, 0), "42");
        let largest = 10_i128.pow(38) - 1;
        assert_eq!(text(largest, 0), "9".repeat(38));
    }

    #[test]
    fn money_has_four_digits() {
        let value = decode(&ColumnData::F64(Some(-1.5)), ColumnType::Money).unwrap();
        assert_eq!(value, Value::Decimal("-1.5000".to_owned()));
    }

    #[test]
    fn a_date_starts_at_the_first_day_of_its_type() {
        let old = time::DateTime::new(-53_690, 0);
        assert_eq!(
            read(ColumnData::DateTime(Some(old))),
            "1753-01-01 00:00:00.000"
        );
        let date = time::Date::new(0);
        assert_eq!(read(ColumnData::Date(Some(date))), "0001-01-01");
        // One minute is the smallest unit.
        let small = time::SmallDateTime::new(1, 61);
        assert_eq!(
            read(ColumnData::SmallDateTime(Some(small))),
            "1900-01-02 01:01:00"
        );
    }

    #[test]
    fn a_datetime_has_milliseconds() {
        let text = |fragments| {
            let value = time::DateTime::new(0, fragments);
            read(ColumnData::DateTime(Some(value)))
        };
        assert_eq!(text(1), "1900-01-01 00:00:00.003");
        assert_eq!(text(2), "1900-01-01 00:00:00.007");
        assert_eq!(text(299), "1900-01-01 00:00:00.997");
    }

    #[test]
    fn a_time_with_an_offset_is_local() {
        // 2026-12-31 23:15:00.1234567 in UTC.
        let days = 739_980;
        let increments = (23 * 3600 + 15 * 60) * 10_000_000 + 1_234_567;
        let utc = time::DateTime2::new(time::Date::new(days), time::Time::new(increments, 7));
        assert_eq!(
            read(ColumnData::DateTime2(Some(utc))),
            "2026-12-31 23:15:00.1234567"
        );
        let value = time::DateTimeOffset::new(utc, 540);
        assert_eq!(
            read(ColumnData::DateTimeOffset(Some(value))),
            "2027-01-01 08:15:00.1234567 +09:00"
        );
        let value = time::DateTimeOffset::new(utc, -210);
        assert_eq!(
            read(ColumnData::DateTimeOffset(Some(value))),
            "2026-12-31 19:45:00.1234567 -03:30"
        );
    }
}
