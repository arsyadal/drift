# Drift Architecture

Drift is structured as a **modular monolith** using a Rust Cargo Workspace. As a local-first developer toolkit, it requires no background daemon or cloud service.

## Crate Layout

### MVP (v0.1)
- **`dbdrift-core`**: Core domain models (`DatabaseSchema`, tables, columns, indexes, constraints, procedures, views, functions, triggers, sequences), TOML configuration loader, safety policy, conservative SQL normalizer, environment mapping, deterministic diff engine, preliminary deployment planner, snapshot I/O with SHA-256 integrity hashing, and report formatters.
- **`dbdrift-mssql`**: Microsoft SQL Server read-only metadata inspector built on `tiberius` and `tokio`. Reads system catalogs (`sys.tables`, `sys.columns`, `sys.indexes`, `sys.foreign_keys`, `sys.sql_modules`, `sys.objects`, `sys.triggers`) and flags inaccessible definitions as `UNKNOWN`.
- **`dbdrift`** (`crates/dbdrift-cli`): Command-line interface built on `clap` (installs the `drift` binary), providing Git/uv-style terminal output, JSON export, offline snapshot comparison, and CI exit codes.

### Planned Expansion (v0.2+)
- `dbdrift-data`: Memory-bounded chunked row comparison and hashing
- `dbdrift-tui`: Interactive Ratatui terminal UI with side-by-side SQL diff
- `dbdrift-postgres` / `dbdrift-mysql`: Additional database adapters implementing `DatabaseInspector`

## Design Principles

1. **Deterministic Output**: All object collections and diff entries are sorted by `(object_type, schema, name)` so identical inputs always yield byte-identical reports.
2. **Conservative SQL Normalization**: Whitespace and comment normalization parses SQL tokens carefully so string literals (`'...'`), bracketed identifiers (`[...]`), and quoted identifiers (`"..."`) are never silently altered.
3. **Never Guess on Missing Metadata**: If `VIEW DEFINITION` or equivalent permissions are missing for a programmable object, the adapter records `definition_accessible = false`, and the diff engine emits `UNKNOWN` rather than `ADDED`/`REMOVED`/`IDENTICAL`.
4. **Adapter Abstraction**: All database-specific logic lives behind the async `DatabaseInspector` trait in `drift-core`.
