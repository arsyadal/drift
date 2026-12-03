# Drift Development Roadmap

## v0.1 — Core MVP ✅
- SQL Server read-only connection & permission check (`drift connect`)
- Schema & programmable object metadata inspection (`drift inspect`)
- Deterministic diff engine (`ADDED`, `REMOVED`, `MODIFIED`, `IDENTICAL`, `UNKNOWN`)
- Conservative SQL normalizer & environment reference mapping
- Local JSON schema snapshots & offline diff (`drift snapshot`, `drift diff`, `drift verify`)
- Terminal & JSON reports with CI exit codes

## v0.2 — Deployment Intelligence, Data Diff, TUI & Multi-DB ✅
- Topological dependency graph (FK, index, trigger ordering + cycle detection)
- Forward synchronization SQL script & best-effort rollback script generation (`drift plan --sql --rollback`)
- SQL Server Agent Jobs (`msdb`) comparison + procedure parameters & module options
- Memory-bounded streaming row comparison & deterministic SHA-256 hashing (`dbdrift-data`, `drift data diff`)
- Standalone air-gapped HTML & Markdown report exporters (`dbdrift-report`, `drift export`)
- Interactive Ratatui TUI with side-by-side SQL diff, search, and filters (`dbdrift-tui`, `drift tui`)
- PostgreSQL & MySQL/MariaDB adapters (`dbdrift-postgres`, `dbdrift-mysql`)
- Controlled non-production apply with strict safety guards (`drift apply`)
- Reproducible Criterion benchmark suite (1,000-object diff)

## v1.0 — Production-Grade Hardening (Next)
- Live Testcontainers integration tests against SQL Server, PostgreSQL, and MySQL containers
- External security review & extended regression fixtures
- Pre-built cross-platform release binaries via GitHub Releases (`cargo-dist`)

## Post-v1.0 Ideas
- `Drift Watch` (scheduled drift detection)
- `Drift Mask` (PII anonymization when syncing down to DEV)
- `Drift MCP` (read-only Model Context Protocol server for AI coding agents)
- `Drift Policy` (policy-as-code deployment gates)
- `Drift Desktop` (optional Tauri GUI)
