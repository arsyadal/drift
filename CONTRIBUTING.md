# Contributing to Drift

Thank you for your interest in contributing to **Drift**!

## Development Setup

1. Install the latest stable Rust toolchain via [rustup](https://rustup.rs/).
2. Run the test suite:
   ```bash
   cargo test --workspace
   ```
3. Test the CLI offline using synthetic fixtures:
   ```bash
   cargo run -- diff tests/fixtures/dev_snapshot.json tests/fixtures/prod_snapshot.json --show-sql
   ```

## Guidelines

- **Synthetic Data Only**: Never commit real credentials, proprietary schemas, internal server names, or production data. All fixtures must be synthetic.
- **Safety First**: Preserve read-only defaults, TLS verification, and explicit `UNKNOWN` classification when metadata permissions are missing.
- **Deterministic Output**: Ensure all schema collections and diff reports remain deterministically ordered.
- **Conventional Commits**: Use clear commit messages (`feat:`, `fix:`, `docs:`, `test:`, `chore:`).
