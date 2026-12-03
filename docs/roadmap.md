# Drift Development Roadmap

## v0.1 — Core MVP
- SQL Server read-only connection & permission check (`drift connect`)
- Schema & programmable object metadata inspection (`drift inspect`)
- Deterministic diff engine (`ADDED`, `REMOVED`, `MODIFIED`, `IDENTICAL`, `UNKNOWN`)
- Conservative SQL normalizer for stored procedures, views, functions, triggers
- Environment reference mapping
- Local JSON schema snapshots & offline diff (`drift snapshot`, `drift diff`, `drift verify`)
- Preliminary read-only deployment plan preview (`drift plan`)
- Terminal & JSON reports with CI exit codes

## v0.2 — Deployment Intelligence
- Object dependency graph & topological ordering
- Reviewable SQL synchronization script generation
- Enhanced risk assessment & safety rules

## v0.3 — Data Intelligence
- Opt-in row comparison with primary/composite keys
- Chunked streaming & deterministic SHA-256 row hashing
- Filtered comparisons & column exclusions
- Value redaction in reports by default

## v0.4 — Developer Experience
- Interactive TUI with Ratatui (side-by-side diff, search, status filters)
- HTML & Markdown report exporters
- Git integration

## v0.5 — Multi-Database
- PostgreSQL and MySQL adapters
- Adapter SDK
- Controlled non-production apply

## v1.0 — Production-Grade Release
- Security review & regression suite
- Reproducible Criterion benchmarks
- Cross-platform binary distribution (Windows, macOS, Linux)
