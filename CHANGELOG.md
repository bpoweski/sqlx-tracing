# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- align span attributes with the stable OpenTelemetry database semantic conventions: `db.name` → `db.namespace`, `db.operation` → `db.operation.name`, `db.sql.table` → `db.collection.name`, `net.peer.name` → `server.address`, `net.peer.port` → `server.port`
- name spans after `db.query.summary` (e.g. `SELECT users`) instead of the SQLx client method, per the conventions' span-naming rule; statements whose leading verb is unrecognized keep their `sqlx.*` name
- record `error.type` as the SQLSTATE (or a stable variant name for non-database errors) rather than the non-conforming `client` / `server` classification
- upgrade sqlx dependency from 0.8 to 0.9
- adapt tracing instrumentation for sqlx 0.9's consuming `Execute` API and `SqlStr` type (queries are decomposed and reconstructed via `prepare_query` before execution)
- declare Rust 1.94 as the minimum supported version to match sqlx 0.9

### Added

- derive `db.operation.name`, `db.collection.name`, and `db.query.summary` from the statement, via a scanner that skips comments, string literals, and CTE bodies
- span `BEGIN`, `COMMIT`, and `ROLLBACK` (`Pool::begin`, `Pool::try_begin`, `Transaction::commit`, `Transaction::rollback`), which previously bypassed the traced executor and so left transaction boundaries and commit latency invisible in the span tree
- add `offline` feature to enable `Executor::describe` tracing for compile-time `query!` / offline mode (sqlx 0.9 gates `describe` behind its own offline support; enable with `sqlx-tracing/offline` alongside your database feature, e.g. `features = ["postgres", "offline"]`)
- add SQLite compile-time `query!` coverage for pools, acquired connections, and transaction executors

### Fixed

- gate `describe` implementations behind `offline` so the crate builds without enabling sqlx's offline machinery by default (fixes `cargo publish` verify failures)
- preserve SQLx `Execute::persistent()` and prepared statement metadata while reconstructing queries for tracing
- record `fetch_many` operations with a dedicated `sqlx.fetch_many` span name

### Removed

- drop `db.response.affected_rows` (not a registered attribute, and never populated), `error.message` (deprecated in the registry), and `error.stacktrace` (no such span attribute — the message remains on `otel.status_description`)

## [0.2.1](https://github.com/jdrouet/sqlx-tracing/compare/v0.2.0...v0.2.1) - 2026-04-26

### Added

- add MySQL support ([#4](https://github.com/jdrouet/sqlx-tracing/pull/4))
- *(pool)* Add try_begin method ([#10](https://github.com/jdrouet/sqlx-tracing/pull/10))
- add `Transaction::commit` and `Transaction::rollback` ([#5](https://github.com/jdrouet/sqlx-tracing/pull/5))

### Fixed

- relax Clone bound on Pool<DB> ([#14](https://github.com/jdrouet/sqlx-tracing/pull/14))

### Other

- bump dependencies ([#15](https://github.com/jdrouet/sqlx-tracing/pull/15))

## [0.2.0](https://github.com/jdrouet/sqlx-tracing/compare/v0.1.0...v0.2.0) - 2025-10-02

### Added

- add attributes to pool
- make sure returned_rows is populated
- trace on pool connections and transactions
- make it work with PoolConnection
- make transaction part compile
- create pool-connection and transaction

### Fixed

- unused import
- create separate builder for sqlite and postgres
- please clippy
- remove unused traits

### Other

- use opentelemetry-testing from registry
- comment the code
- update readme with pool builder
- ensure pool queries are traced
- release v0.1.0

## [0.1.0](https://github.com/jdrouet/sqlx-tracing/releases/tag/v0.1.0) - 2025-09-07

### Other

- configure for auto release
- update cargo.toml
- set versions in dev deps
- add readme
- configure
- check that it works for sqlite and postgres
- simple project
