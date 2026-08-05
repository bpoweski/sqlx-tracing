# sqlx-tracing

**sqlx-tracing** is a Rust library that provides OpenTelemetry-compatible tracing for SQLx database operations. It wraps SQLx connection pools and queries with tracing spans, enabling detailed observability of database interactions in distributed systems.

## Features

- **Automatic Tracing**: All SQLx queries executed through the provided pool are traced using [tracing](https://docs.rs/tracing) spans.
- **OpenTelemetry Integration**: Traces are compatible with OpenTelemetry, making it easy to export to collectors and observability platforms.
- **Semantic Conventions**: Spans follow the stable [OpenTelemetry database conventions](https://opentelemetry.io/docs/specs/semconv/database/database-spans/) — see the table below.
- **Error Recording**: A failed statement sets the span status, and records the SQLSTATE as `error.type` and `db.response.status_code`.
- **Returned Rows**: The number of rows returned by queries is recorded for observability.
- **Database Agnostic**: Supports PostgreSQL, MySQL, and SQLite via feature flags.
- **SQLx Macros**: Supports compile-time checked `query!` macros with the `offline` feature.

## Span Attributes

Spans are named after `db.query.summary` (for example `SELECT users`) rather than
after the SQLx client method that issued them, as the conventions prescribe. A
statement whose leading verb is not recognized keeps its `sqlx.*` name and omits
the derived attributes — an absent attribute is correct, a guessed one is not.

| Attribute | Value |
|---|---|
| `db.system.name` | `postgresql`, `mysql`, or `sqlite` |
| `db.namespace` | Database name, from the connection URL |
| `db.query.text` | The statement as executed |
| `db.query.summary` | `{operation} {table}`, e.g. `SELECT users` |
| `db.operation.name` | Leading SQL verb, e.g. `SELECT` |
| `db.collection.name` | Table the statement acts on |
| `db.response.returned_rows` | Row count, on the non-streaming fetch paths |
| `db.response.status_code` | SQLSTATE, on failure |
| `error.type` | SQLSTATE, or a stable variant name for non-database errors |
| `server.address` / `server.port` | Database host and port |
| `peer.service` | Pool name, when set via `PoolBuilder::with_name` |

## Requirements

- Rust 1.94 or newer (MSRV)

## Usage

Add `sqlx-tracing` to your `Cargo.toml`:

```toml
[dependencies]
sqlx-tracing = { version = "0.2", features = ["postgres"] }
sqlx = { version = "0.9", default-features = false, features = ["postgres", "runtime-tokio"] }
tracing = "0.1"
```

Enable the desired database feature:

- For PostgreSQL: `features = ["postgres"]`
- For MySQL: `features = ["mysql"]`
- For SQLite: `features = ["sqlite"]`
- For SQLx `query!` / offline support: add `offline`, for example `features = ["postgres", "offline"]`

Wrap your SQLx pool:

```rust,ignore
let pool = sqlx::PgPool::connect(&url).await?;
// the attributes will be resolved from the url
let traced_pool = sqlx_tracing::Pool::from(pool);
// or manually overwrite them
let traced_pool = sqlx_tracing::PoolBuilder::from(pool)
    .with_name("my-domain-database")
    .with_database("database")
    .with_host("somewhere")
    .with_port(1234)
    .build();
```

Use the traced pool as you would a normal SQLx pool:

```rust,ignore
let result: Option<i32> = sqlx::query_scalar("select 1")
    .fetch_optional(&traced_pool)
    .await?;
```

This also works with pool connections:

```rust,ignore
let mut conn = traced_pool.acquire().await?;
let result: Option<i32> = sqlx::query_scalar("select 1")
    .fetch_optional(&mut conn)
    .await?;
```

And transactions:

```rust,ignore
let mut tx = traced_pool.begin().await?;
let result: Option<i32> = sqlx::query_scalar("select 1")
    .fetch_optional(&mut tx.executor())
    .await?;
```

With the `offline` feature, SQLx compile-time checked queries use the same executors:

```rust,ignore
// column name needed for query! macro, use alias
let row = sqlx::query!("select 1 as col1")
    .fetch_optional(&traced_pool)
    .await?;
```

## OpenTelemetry Integration

To export traces, set up an OpenTelemetry collector and configure the tracing subscriber with the appropriate layers. See the `tests/common.rs` for a full example using `opentelemetry`, `opentelemetry-otlp`, and `tracing-opentelemetry`.

## Testing

Integration tests are provided for PostgreSQL, MySQL, and SQLite, using [testcontainers](https://docs.rs/testcontainers) and a local OpenTelemetry collector.

## License

Licensed under MIT.

## Contributing

Contributions and issues are welcome! Please open a PR or issue on GitHub.
