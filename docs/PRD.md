# DRIFT — Product Requirements Document (PRD v0.1)

**Tagline:** Know what changed. Sync with confidence.

| Attribute | Specification |
| --- | --- |
| **Product** | Drift |
| **Version** | PRD v0.1 |
| **Status** | Proposed / MVP In Progress |
| **Category** | Database Engineering & DevTools |
| **Language** | Rust |
| **Distribution** | Open source |
| **License** | Apache 2.0 |
| **Platform** | Windows, macOS, Linux |
| **Primary interface** | CLI |
| **Secondary interface** | TUI (Ratatui) |
| **Initial database** | Microsoft SQL Server |
| **Future databases** | PostgreSQL, MySQL, MariaDB, SQLite |

---

## 1. Product Vision

Build a fast, lightweight, reliable, and developer-friendly toolkit for detecting database drift and safely managing database changes across environments.

Drift should make database comparison as intuitive as using Git.

## 2. Market Positioning

| Competitor | Focus |
| --- | --- |
| Microsoft SqlPackage | SQL Server schema deployment |
| Redgate SQL Compare | Enterprise database comparison |
| Atlas | Schema management and migrations |
| DBDiff | Schema and data comparison |
| **Drift** | Lightweight, multi-environment, local-first database engineering |

Drift's primary differentiator is not merely being written in Rust, but offering a simple, deep, safe cross-environment database workflow tailored for enterprise infrastructures with restricted internet access and least-privilege permissions.

## 3. Problem Statement

Developers and database administrators frequently encounter:
- Different stored procedure versions between environments.
- Missing tables, columns, indexes, and constraints.
- Inconsistent master and transaction data.
- Undocumented changes in production databases.
- Manual comparison using heavy database management applications.
- Limited database permissions.
- Restricted or air-gapped infrastructure.
- Risky manual database deployments.
- Difficulty generating deployment evidence and rollback plans.

## 4. Product Goals

- Compare database environments using a single command.
- Detect schema, programmable object, and data differences.
- Generate human-readable and machine-readable comparison reports.
- Generate reviewable synchronization scripts.
- Work without requiring external cloud services.
- Support least-privilege database access.
- Integrate with Git and CI/CD workflows.
- Prevent accidental production modifications.

## 5. Non-Goals

The initial version will not replace full database management tools such as SSMS or DBeaver. Drift will not provide real-time replication, database hosting, automatic production deployment, or migration between different database engines.

## 6. Target Users

- Backend developers
- Full-stack developers
- Database administrators (DBAs)
- DevOps engineers & SREs
- Enterprise application support engineers
- Platform engineers

## 7. Core User Stories

- As a developer, I want to compare DEV and PROD stored procedures without manually opening each object.
- As a DBA, I want to review generated SQL before approving deployment.
- As a DevOps engineer, I want CI/CD to detect unexpected database changes.
- As a support engineer, I want to identify missing or mismatched records.
- As an enterprise developer, I want to perform comparisons without administrator permissions.
- As an auditor, I want exportable evidence of database changes.

## 8. Functional Requirements

| ID | Feature | Priority |
| --- | --- | --- |
| FR-01 | Connection profiles | P0 |
| FR-02 | Database metadata inspection | P0 |
| FR-03 | Schema comparison | P0 |
| FR-04 | Stored procedure comparison | P0 |
| FR-05 | Index and constraint comparison | P0 |
| FR-06 | View, function and trigger comparison | P0 |
| FR-07 | Local schema snapshots | P0 |
| FR-08 | Terminal and JSON reports | P0 |
| FR-09 | Read-only safety policy | P0 |
| FR-10 | SQL synchronization script generation | P1 |
| FR-11 | Data comparison | P1 |
| FR-12 | SQL Server Agent job comparison | P1 |
| FR-13 | HTML and Markdown reports | P1 |
| FR-14 | Environment-specific mapping | P1 |
| FR-15 | Interactive terminal UI (Ratatui) | P1 |
| FR-16 | Git and CI/CD integration | P1 |
| FR-17 | Rollback script generation where possible | P2 |
| FR-18 | PostgreSQL and MySQL adapters | P2 |
| FR-19 | Controlled non-production apply | P2 |
| FR-20 | Desktop interface (Tauri) | P3 |

*P0 = MVP; P1 = first stable release; P2 = expansion; P3 = optional.*

## 9. Comparison Engine

Each database object must have a deterministic comparison result:
- **ADDED**: present in the desired source but missing from the target.
- **REMOVED**: present only in the target.
- **MODIFIED**: exists in both but has different definitions.
- **IDENTICAL**: matches under the selected comparison policy.
- **UNKNOWN**: insufficient metadata, permissions, or unsupported object type.

> The engine must never classify inaccessible objects as missing or identical.

## 10. Data Comparison (P1)

Data comparison must support:
- Explicit opt-in table selection
- Primary key or user-defined unique comparison key (including composite keys)
- Missing rows, additional rows, and modified column values
- Configurable column exclusions and filtered comparisons
- Chunked processing and deterministic row hashing
- Configurable query timeouts

Sensitive row values must be excluded from reports by default. Tables without a reliable unique key must be reported as unsupported for row-level synchronization.

## 11. Safety Requirements

- Comparison and inspection are read-only by default.
- Production environments are protected by configuration (`protected = true`).
- Destructive operations are blocked by default.
- Generated scripts require manual review.
- Source and target are always displayed explicitly.
- Database credentials must never appear in logs.
- TLS certificate verification is enabled by default.
- Insufficient permissions must produce an explicit warning and `UNKNOWN` classification.
- Unsupported migrations must be blocked instead of guessed.
- Connection and query timeouts must be configurable.

The MVP does not execute schema or data modifications.

## 12. Non-Functional Requirements

- Cross-platform binary distribution (Windows, macOS, Linux)
- No mandatory cloud dependency or telemetry
- Deterministic comparison results
- Bounded memory usage during data comparison
- Structured logs and actionable error messages
- Cancellation support for long-running operations
- Extensible database adapter architecture
- Reproducible builds and integration tests
- Offline snapshot comparison

## 13. Success Metrics

Initial engineering targets (to be validated via reproducible benchmarks):
- Inspect and compare 1,000 supported schema objects within 10 seconds on a controlled local benchmark.
- Process 1,000,000 rows using a memory-bounded comparison algorithm.
- Zero false classifications in the supported-object test suite.
- Deterministic reports for identical inputs.
- Zero unexpected database writes during inspection.
- Clean build and test pass on Windows, macOS, and Linux.

## 14. Definition of Done — MVP (v0.1)

The MVP is complete when a developer can:
1. Configure two SQL Server connections.
2. Test connection and metadata permissions.
3. Compare tables, procedures, views, functions, indexes, and triggers.
4. Identify added, removed, modified, and unknown objects.
5. Export a JSON report.
6. Save database schema snapshots.
7. Compare snapshots offline.
8. Run the comparison in CI with meaningful exit codes.
9. Complete the entire workflow without database write permissions.
