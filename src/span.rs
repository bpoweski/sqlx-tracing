use sqlx::{Database, Execute};

use crate::Attributes;

pub(crate) struct Reconstructed<DB: Database> {
    sql: sqlx::SqlStr,
    statement: Option<DB::Statement>,
    arguments: Option<DB::Arguments>,
    persistent: bool,
}

impl<'q, DB> Execute<'q, DB> for Reconstructed<DB>
where
    DB: Database,
{
    fn sql(self) -> sqlx::SqlStr {
        self.sql
    }

    fn statement(&self) -> Option<&DB::Statement> {
        self.statement.as_ref()
    }

    fn take_arguments(&mut self) -> Result<Option<DB::Arguments>, sqlx::error::BoxDynError> {
        Ok(self.arguments.take())
    }

    fn persistent(&self) -> bool {
        self.persistent
    }
}

/// Extracts SQL for tracing, then rebuilds a query value for the inner executor.
///
/// Required because sqlx 0.9's [`Execute::sql()`] consumes the query.
pub(crate) fn prepare_query<'q, DB, E>(
    name: &'static str,
    mut query: E,
    attributes: &Attributes,
) -> Result<(Reconstructed<DB>, tracing::Span), sqlx::Error>
where
    DB: Database + crate::prelude::Database,
    E: Execute<'q, DB>,
{
    let statement = query.statement().cloned();
    let persistent = query.persistent();
    let arguments = query.take_arguments().map_err(sqlx::Error::Encode)?;
    let sql = query.sql();
    let span = span_for_sql::<DB>(name, sql.as_ref(), attributes);
    Ok((
        Reconstructed {
            sql,
            statement,
            arguments,
            persistent,
        },
        span,
    ))
}

/// Creates a tracing span for a SQL string without decomposing an [`Execute`] value.
///
/// Attribute names follow the stable OpenTelemetry database conventions. The
/// `otel.*` fields are not attributes: they are the `tracing-opentelemetry`
/// bridge's controls for span kind, name, and status.
pub(crate) fn span_for_sql<DB: crate::prelude::Database>(
    name: &'static str,
    statement: impl AsRef<str>,
    attributes: &Attributes,
) -> tracing::Span {
    // Operation names must be string literals for tracing callsites.
    macro_rules! span {
        ($name:literal) => {
            tracing::info_span!(
                $name,
                // Table the statement acts on (filled below when recognized)
                "db.collection.name" = tracing::field::Empty,
                // Database name (if available)
                "db.namespace" = attributes.database,
                // Leading SQL verb (filled below when recognized)
                "db.operation.name" = tracing::field::Empty,
                // Low-cardinality restatement of the query (filled below)
                "db.query.summary" = tracing::field::Empty,
                // The SQL query text
                "db.query.text" = statement.as_ref(),
                // Number of returned rows (to be filled after execution)
                "db.response.returned_rows" = tracing::field::Empty,
                // SQLSTATE of a failed statement (to be filled on error)
                "db.response.status_code" = tracing::field::Empty,
                // Database system (e.g., "postgresql", "sqlite")
                "db.system.name" = DB::SYSTEM,
                // Low-cardinality error classification (to be filled on error)
                "error.type" = tracing::field::Empty,
                // Database server host and port
                "server.address" = attributes.host,
                "server.port" = attributes.port,
                // OpenTelemetry bridge fields
                "otel.kind" = "client",
                "otel.name" = tracing::field::Empty,
                "otel.status_code" = tracing::field::Empty,
                "otel.status_description" = tracing::field::Empty,
                // Peer service name (if set)
                "peer.service" = attributes.name,
            )
        };
    }

    let span = match name {
        "sqlx.begin" => span!("sqlx.begin"),
        "sqlx.commit" => span!("sqlx.commit"),
        "sqlx.rollback" => span!("sqlx.rollback"),
        "sqlx.describe" => span!("sqlx.describe"),
        "sqlx.execute" => span!("sqlx.execute"),
        "sqlx.execute_many" => span!("sqlx.execute_many"),
        "sqlx.fetch" => span!("sqlx.fetch"),
        "sqlx.fetch_all" => span!("sqlx.fetch_all"),
        "sqlx.fetch_many" => span!("sqlx.fetch_many"),
        "sqlx.fetch_one" => span!("sqlx.fetch_one"),
        "sqlx.fetch_optional" => span!("sqlx.fetch_optional"),
        "sqlx.prepare" => span!("sqlx.prepare"),
        "sqlx.prepare_with" => span!("sqlx.prepare_with"),
        _ => span!("sqlx.query"),
    };

    record_summary(&span, statement.as_ref());
    span
}

/// Records the query descriptors and renames the span to `db.query.summary`, as
/// the conventions prescribe. A statement the scanner cannot read leaves the
/// fields unset and the span under its `sqlx.*` name, which is more useful than
/// a guess.
fn record_summary(span: &tracing::Span, statement: &str) {
    let summary = crate::summary::summarize(statement);
    if let Some(operation) = summary.operation {
        span.record("db.operation.name", operation);
    }
    if let Some(target) = summary.target {
        span.record("db.collection.name", target);
    }
    if let Some(text) = summary.text() {
        span.record("db.query.summary", text.as_str());
        span.record("otel.name", text.as_str());
    }
}

/// Prepares a query for execution and returns the reconstructed query with its tracing span.
///
/// Macro to instrument a SQLx operation with OpenTelemetry-compatible fields.
///
/// - `$name`: The operation name (e.g., `"sqlx.execute"`).
/// - `$query`: The query value implementing [`sqlx::Execute`].
/// - `$attributes`: Connection or pool attributes for peer and db context.
///
/// This macro is used internally by the crate to instrument all major SQLx operations.
macro_rules! instrument {
    ($name:expr, $query:expr, $attributes:expr) => {
        $crate::span::prepare_query($name, $query, $attributes)
    };
}

pub(crate) use instrument;

/// Records that a single row was returned in the current tracing span.
/// Used for fetch_one operations.
pub fn record_one<T>(_value: &T) {
    let span = tracing::Span::current();
    span.record("db.response.returned_rows", 1);
}

/// Records whether an optional row was returned in the current tracing span.
/// Used for fetch_optional operations.
pub fn record_optional<T>(value: &Option<T>) {
    let span = tracing::Span::current();
    span.record(
        "db.response.returned_rows",
        if value.is_some() { 1 } else { 0 },
    );
}

/// Whether an error means the statement failed, as opposed to succeeding and
/// matching nothing.
///
/// `fetch_one` and `fetch_optional` turn an empty result set into
/// [`sqlx::Error::RowNotFound`], but the database executed the statement and
/// answered it. Marking that span failed paints every "does this row exist?"
/// lookup red and buries the statements that genuinely broke — and it disagrees
/// with the caller, which reports the same outcome as an ordinary not-found.
fn is_operation_failure(err: &sqlx::Error) -> bool {
    !matches!(err, sqlx::Error::RowNotFound)
}

/// Records error details in the current tracing span for a SQLx error.
/// Sets OpenTelemetry status and error fields for observability backends.
///
/// The message rides on `otel.status_description`, which is where the conventions
/// put it; there is no span attribute for a stacktrace.
///
/// `error.type` is recorded for every error, including the ones that leave the
/// span status unset: the classification is still worth querying even when the
/// outcome was not a failure.
pub fn record_error(err: &sqlx::Error) {
    let span = tracing::Span::current();
    if is_operation_failure(err) {
        span.record("otel.status_code", "error");
        span.record("otel.status_description", err.to_string());
    }

    // A SQLSTATE is exactly what `error.type` asks for — a stable, low-cardinality
    // classification native to the DBMS — so it stands in for the generic variant
    // name whenever the server supplied one.
    if let sqlx::Error::Database(db_err) = err
        && let Some(code) = db_err.code()
    {
        span.record("db.response.status_code", code.as_ref());
        span.record("error.type", code.as_ref());
        return;
    }
    span.record("error.type", error_type(err));
}

/// Classifies a non-database error. The values are fixed strings rather than
/// formatted text so `error.type` stays low-cardinality, per the conventions.
fn error_type(err: &sqlx::Error) -> &'static str {
    match err {
        sqlx::Error::AnyDriverError(_) => "any_driver_error",
        sqlx::Error::BeginFailed => "begin_failed",
        sqlx::Error::ColumnDecode { .. } => "column_decode",
        sqlx::Error::ColumnIndexOutOfBounds { .. } => "column_index_out_of_bounds",
        sqlx::Error::ColumnNotFound(_) => "column_not_found",
        sqlx::Error::ConfigFile(_) => "config_file",
        sqlx::Error::Configuration(_) => "configuration",
        sqlx::Error::Database(_) => "database",
        sqlx::Error::Decode(_) => "decode",
        sqlx::Error::Encode(_) => "encode",
        sqlx::Error::InvalidArgument(_) => "invalid_argument",
        sqlx::Error::InvalidSavePointStatement => "invalid_save_point_statement",
        sqlx::Error::Io(_) => "io",
        sqlx::Error::Migrate(_) => "migrate",
        sqlx::Error::PoolClosed => "pool_closed",
        sqlx::Error::PoolTimedOut => "pool_timed_out",
        sqlx::Error::Protocol(_) => "protocol",
        sqlx::Error::RowNotFound => "row_not_found",
        sqlx::Error::Tls(_) => "tls",
        sqlx::Error::TypeNotFound { .. } => "type_not_found",
        sqlx::Error::WorkerCrashed => "worker_crashed",
        // `sqlx::Error` is non-exhaustive; `_OTHER` is the conventions' fallback.
        _ => "_OTHER",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "sqlite")]
    #[test]
    fn prepare_query_preserves_persistent_flag() {
        use sqlx::Execute;

        let attributes = Attributes::default();
        let query = sqlx::query::<sqlx::Sqlite>("select 1").persistent(false);

        let (query, _) =
            prepare_query::<sqlx::Sqlite, _>("sqlx.fetch_optional", query, &attributes).unwrap();

        assert!(!query.persistent());
    }

    #[test]
    fn an_empty_result_set_is_not_an_operation_failure() {
        assert!(!is_operation_failure(&sqlx::Error::RowNotFound));
    }

    #[test]
    fn a_driver_failure_is_an_operation_failure() {
        assert!(is_operation_failure(&sqlx::Error::PoolTimedOut));
        assert!(is_operation_failure(&sqlx::Error::PoolClosed));
        assert!(is_operation_failure(&sqlx::Error::WorkerCrashed));
    }

    #[test]
    fn every_error_is_classified() {
        assert_eq!(error_type(&sqlx::Error::RowNotFound), "row_not_found");
        assert_eq!(error_type(&sqlx::Error::PoolTimedOut), "pool_timed_out");
    }
}
