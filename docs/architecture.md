# Drift Architecture

Drift is structured as a **modular monolith** using a Rust Cargo Workspace. As a local-first developer toolkit, it requires no background daemon or cloud service.

## Crate Layout (v0.2)

- **`dbdrift-core`**: Core domain models (`DatabaseSchema`, tables, columns, indexes, constraints, procedures with parameters/options, views, functions, triggers, sequences, SQL Agent jobs), TOML configuration loader, safety policy, conservative SQL normalizer, environment mapping, deterministic diff engine, Kahn's topological dependency planner, forward & rollback SQL generator, snapshot I/O with SHA-256 integrity hashing, and controlled apply safety guards.
- **`dbdrift-data`**: Memory-bounded streaming merge-join row comparison engine (`DataReader`, `InMemoryDataReader`, deterministic SHA-256 row hashing, column exclusions, value redaction by default).
- **`dbdrift-report`**: Standalone air-gapped HTML (inline CSS, zero external CDN requests) and GitHub-Flavored Markdown report exporters for both schema and data comparisons.
- **`dbdrift-tui`**: Interactive terminal UI built on Ratatui + Crossterm with side-by-side SQL diff, status tabs, live object search, and scrolling.
- **`dbdrift-mssql`**: Microsoft SQL Server read-only metadata inspector (`sys.*` + optional `msdb` Agent Jobs), streaming `DataReader`, and guarded `DatabaseApplier` built on `tiberius` + `tokio`.
- **`dbdrift-postgres`**: PostgreSQL read-only metadata inspector (`information_schema` + `pg_catalog`) and guarded `DatabaseApplier` built on `sqlx` (`tls-rustls`).
- **`dbdrift-mysql`**: MySQL / MariaDB read-only metadata inspector (`information_schema`) and guarded `DatabaseApplier` built on `sqlx` (`tls-rustls`).
- **`dbdrift`** (`crates/dbdrift-cli`): Command-line interface built on `clap` (installs the `drift` binary), uniting all crates under a single Git/uv-style CLI.

## Design Principles

1. **Deterministic Output**: All object collections and diff entries are sorted deterministically so identical inputs always yield byte-identical reports.
2. **Conservative SQL Normalization**: Whitespace and comment normalization parses SQL tokens carefully so string literals (`'...'`), bracketed identifiers (`[...]`), and quoted identifiers (`"..."`) are never silently altered.
3. **Never Guess on Missing Metadata**: If `VIEW DEFINITION` or `msdb` permissions are missing, the adapter records explicit warnings and emits `UNKNOWN` rather than falsely classifying objects as missing or identical.
4. **Strict Separation of Read vs. Write**: `DatabaseInspector` is strictly read-only; write execution lives behind the separate `DatabaseApplier` trait and requires passing `validate_apply_guard`.
