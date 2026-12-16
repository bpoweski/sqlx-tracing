#![cfg(feature = "sqlite")]

use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use sqlx::sqlite::SqlitePoolOptions;
use tracing::Instrument;
use tracing::field::{Field, Visit};
use tracing::span::{Id, Record};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;

/// Collects `(span name, error.type)` for every error recorded on a span.
#[derive(Clone, Default)]
struct RecordedErrors(Arc<Mutex<Vec<(String, String)>>>);

struct ErrorType(Option<String>);

impl Visit for ErrorType {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "error.type" {
            self.0 = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, _field: &Field, _value: &dyn Debug) {}
}

impl<S> Layer<S> for RecordedErrors
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let mut error = ErrorType(None);
        values.record(&mut error);
        if let Some(error) = error.0 {
            let name = ctx.span(id).unwrap().name().to_owned();
            self.0.lock().unwrap().push((name, error));
        }
    }
}

impl RecordedErrors {
    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn caller_span() -> tracing::Span {
    // Declares the same field, so a misplaced error is recorded here instead of being dropped.
    tracing::info_span!("caller", "error.type" = tracing::field::Empty)
}

#[tokio::test]
async fn transaction_errors_are_recorded_on_their_own_span() {
    let errors = RecordedErrors::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(errors.clone()));

    let inner = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let pool = sqlx_tracing::Pool::from(inner.clone());

    sqlx::raw_sql(
        "create table parent (id integer primary key);
         create table child (
             parent_id integer references parent (id) deferrable initially deferred
         );",
    )
    .execute(&inner)
    .await
    .unwrap();

    // The deferred foreign key is only checked by the commit itself.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("insert into child values (1)")
        .execute(&mut tx.executor())
        .await
        .unwrap();
    tx.commit().instrument(caller_span()).await.unwrap_err();
    assert_eq!(errors.take(), [("sqlx.commit".into(), "787".into())]);

    inner.close().await;
    let begin = async { pool.begin().await.map(drop) };
    begin.instrument(caller_span()).await.unwrap_err();
    assert_eq!(errors.take(), [("sqlx.begin".into(), "pool_closed".into())]);
}
