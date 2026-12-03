# Drift (`dbdrift`) — Database Diff & Sync

> **Know what changed. Sync with confidence.**

[![Crates.io](https://img.shields.io/crates/v/dbdrift.svg)](https://crates.io/crates/dbdrift)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

Drift is a lightweight, open-source, local-first database engineering toolkit written in **Rust**. It detects schema, programmable object, SQL Server Agent job, and row-level data differences across environments, generates dependency-ordered reviewable SQL & rollback scripts, exports air-gapped HTML/Markdown/JSON audit reports, and includes an interactive Ratatui TUI — all read-only by default without requiring cloud services.

## Features

- **Multi-Engine Schema & Programmable Object Diff**: Microsoft SQL Server (`mssql`), PostgreSQL (`postgres`), and MySQL/MariaDB (`mysql`). Covers tables, columns, primary/foreign keys, constraints, indexes, stored procedures (with options & parameters), views, functions, triggers, sequences, and SQL Server Agent jobs (`msdb`).
- **Conservative SQL Normalizer & Environment Mapping**: Ignores formatting noise without altering string literals or quoted identifiers, and maps intentional cross-environment names (`[mappings.dev_to_prod]`).
- **Dependency-Ordered Deployment Planner & SQL Generator**: Topological ordering (parent tables before child tables, indexes/triggers after tables), risk classification (`LOW`, `REVIEW`, `HIGH`, `BLOCKED`), forward `.sql` generation, and best-effort rollback script generation.
- **Memory-Bounded Streaming Data Diff**: Opt-in table row comparison with primary/composite keys, chunked streaming, deterministic SHA-256 row hashing, column exclusions, and value redaction by default.
- **Interactive Ratatui TUI**: Side-by-side SQL diff viewer (`TARGET · Current` vs `SOURCE · Desired`), live object search (`/`), and status filter tabs (`Tab` / `1-6`).
- **Air-Gapped Reports**: Terminal, JSON, Markdown, and standalone zero-CDN HTML reports for audit evidence and PR reviews.
- **Read-Only & Safety First**: Protected environment guards (`[PROTECTED]`), TLS verification enabled by default, zero telemetry, `UNKNOWN` status when metadata permissions are missing, and strictly guarded non-production `drift apply`.

## Installation

```bash
# Install from crates.io
cargo install dbdrift

# Or build directly from GitHub
cargo install --git https://github.com/arsyadal/drift dbdrift
```

## Quick Start

```bash
# 1. Initialize configuration
drift init

# 2. Export connection strings via environment variables (never committed to Git)
export DRIFT_DEV_URL="Server=localhost,1433;Database=app_dev;User Id=drift_ro;Password=...;TrustServerCertificate=false"
export DRIFT_PROD_URL="Server=prod-db,1433;Database=app_prod;User Id=drift_ro;Password=...;TrustServerCertificate=false"

# 3. Validate connectivity & metadata permissions
drift connect dev
drift connect prod

# 4. Compare environments (read-only)
drift diff dev prod --show-sql

# 5. Launch interactive side-by-side TUI
drift tui dev prod
```

### Try Offline Immediately (No Database Required)

Drift ships with synthetic offline snapshots and datasets in [`tests/fixtures/`](tests/fixtures/):

```bash
# Schema & stored procedure diff
drift diff tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json --show-sql

# Filter stored procedures only
drift diff tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json --only procedures

# Dependency-ordered plan + forward & rollback SQL scripts
drift plan tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json --sql sync.sql --rollback rollback.sql

# Streaming row-level data diff (values redacted by default)
drift data diff tests/fixtures/dev_data.json tests/fixtures/prod_data.json --table dbo.TB_M_PART --key PART_NO --exclude UPDATED_AT

# Export standalone HTML / Markdown audit report
drift export tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json --format html --output report.html

# Launch interactive Ratatui TUI
drift tui tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json
```

## CLI Commands

| Command | Description |
| --- | --- |
| `drift init` | Initialize a `drift.toml` configuration file |
| `drift connect <env>` | Validate connectivity & read-only metadata permissions (`mssql`, `postgres`, `mysql`) |
| `drift inspect <target>` | Inspect schema metadata from a live environment or snapshot |
| `drift snapshot <env>` | Save a deterministic JSON schema snapshot with SHA-256 checksum |
| `drift diff <src> <tgt>` | Compare environments/snapshots (`--only`, `--show-sql`, `--format terminal\|json\|html\|markdown`) |
| `drift verify <tgt> --baseline <file>` | Verify a target environment or snapshot against a baseline snapshot |
| `drift plan <src> <tgt>` | Preview dependency-ordered deployment plan & generate `--sql` / `--rollback` scripts |
| `drift export <src> <tgt>` | Export standalone HTML, Markdown, or JSON comparison reports |
| `drift data diff <src> <tgt>` | Memory-bounded opt-in row comparison (`--table`, `--key`, `--exclude`, `--where`, `--include-values`) |
| `drift tui <src> <tgt>` | Launch interactive Ratatui terminal UI with side-by-side diff |
| `drift apply <src> <tgt>` | Controlled non-production apply guarded by `safety` policy & `--confirm` |

### Exit Codes (CI/CD Friendly)

- `0`: Success, no differences detected
- `2`: Success, differences detected (or blocked operations in `plan`)
- `1`: Configuration, connection, safety-guard, or runtime error

## Workspace Architecture

```text
drift/
├── Cargo.toml
├── crates/
│   ├── dbdrift-core/      # Domain model, config, SQL normalizer, diff engine, DAG planner, SQL/rollback generator, apply safety guard
│   ├── dbdrift-data/      # Memory-bounded streaming chunked row comparator & SHA-256 row hashing
│   ├── dbdrift-report/    # Air-gapped standalone HTML & GitHub-Flavored Markdown exporters
│   ├── dbdrift-tui/       # Interactive Ratatui + Crossterm side-by-side diff TUI
│   ├── dbdrift-mssql/     # SQL Server inspector (sys.*, msdb Agent Jobs), DataReader & Applier
│   ├── dbdrift-postgres/  # PostgreSQL inspector & Applier (sqlx + rustls)
│   ├── dbdrift-mysql/     # MySQL / MariaDB inspector & Applier (sqlx + rustls)
│   └── dbdrift-cli/       # `dbdrift` CLI binary (`drift`)
├── docs/
│   ├── PRD.md
│   ├── architecture.md
│   ├── security.md
│   └── roadmap.md
├── examples/
│   └── drift.toml
└── tests/
    └── fixtures/          # Synthetic offline schema snapshots & data fixtures
```

## Documentation

- [Product Requirements Document (PRD v0.1)](docs/PRD.md)
- [Architecture Overview](docs/architecture.md)
- [Security & Safety Model](docs/security.md)
- [Development Roadmap](docs/roadmap.md)

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
