# Drift — Database Diff & Sync

> **Know what changed. Sync with confidence.**

Drift is a lightweight, open-source, local-first database engineering toolkit written in **Rust**. It detects schema and programmable object differences across environments, validates consistency, produces deterministic reports, and previews safe synchronization plans — all without requiring cloud services or write permissions.

## Why Drift?

- **Git-like workflow**: Compare environments with a single command (`drift diff dev prod`).
- **Read-only by default**: Safe for production inspection with least-privilege database access.
- **Enterprise & air-gapped ready**: Single cross-platform binary, zero cloud dependencies, zero telemetry.
- **Stored procedure & schema focused**: Conservative SQL normalization separates formatting noise from behavioral SQL changes, with explicit environment mapping for intentional cross-environment differences.
- **Offline snapshots**: Capture schema snapshots and diff them offline or in CI/CD pipelines.

## Installation

```bash
# From crates.io (once published)
cargo install dbdrift

# Or directly from GitHub
cargo install --git https://github.com/arsyadal/drift dbdrift
```

## Quick Start

```bash
# 1. Initialize configuration
drift init

# 2. Configure connection URLs via environment variables (never committed to Git)
export DRIFT_DEV_URL="Server=localhost,1433;Database=app_dev;User Id=drift_ro;Password=...;TrustServerCertificate=false"
export DRIFT_PROD_URL="Server=prod-db,1433;Database=app_prod;User Id=drift_ro;Password=...;TrustServerCertificate=false"

# 3. Validate connections and metadata permissions
drift connect dev
drift connect prod

# 4. Compare environments (read-only)
drift diff dev prod
```

### Try Offline Immediately (No Database Required)

Drift includes synthetic schema snapshots in [`tests/fixtures/`](tests/fixtures/):

```bash
cargo run -- diff tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json
cargo run -- diff tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json --only procedures
cargo run -- plan tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json
```

## CLI Commands

| Command | Description |
| --- | --- |
| `drift init` | Initialize a `drift.toml` configuration file |
| `drift connect <env>` | Validate database connectivity and read-only metadata permissions |
| `drift inspect <env>` | Inspect database metadata and summarize objects |
| `drift snapshot <env>` | Save a deterministic JSON schema snapshot locally |
| `drift diff <src> <dst>` | Compare two environments or local snapshot files |
| `drift verify <target>` | Verify a target environment or snapshot against a baseline snapshot |
| `drift plan <src> <dst>` | Preview a read-only deployment plan with preliminary risk classification |

### Exit Codes (CI/CD Friendly)

- `0`: Success, no differences detected
- `2`: Success, differences detected (or blocked operations in `plan`)
- `1`: Configuration, connection, or runtime error

## Workspace Architecture

```text
drift/
├── Cargo.toml
├── crates/
│   ├── dbdrift-core/    # Domain model, config, SQL normalizer, diff engine, planner, reports
│   ├── dbdrift-mssql/   # SQL Server read-only metadata inspector (Tiberius / TDS)
│   └── dbdrift-cli/     # `dbdrift` crate (binary `drift`), terminal renderer, JSON exporter
├── docs/
│   ├── PRD.md         # Product Requirements Document (v0.1)
│   ├── architecture.md
│   ├── security.md
│   └── roadmap.md
├── examples/
│   └── drift.toml
└── tests/
    └── fixtures/      # Synthetic offline snapshots
```

## Documentation

- [Product Requirements Document (PRD v0.1)](docs/PRD.md)
- [Architecture Overview](docs/architecture.md)
- [Security & Safety Model](docs/security.md)
- [Development Roadmap](docs/roadmap.md)

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
