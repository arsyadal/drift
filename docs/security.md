# Drift Security & Safety Model

Drift is designed for enterprise and restricted environments where accidental production writes or credential leaks are unacceptable.

## Core Safety Guarantees

1. **Read-Only by Default**: All MVP commands (`connect`, `inspect`, `snapshot`, `diff`, `verify`, `plan`) execute read-only metadata queries only. No DDL or DML statements are ever executed in v0.1.
2. **Protected Environments**: Environments marked `protected = true` (such as `prod`) are clearly badged `[PROTECTED]` in terminal output and blocked from automated apply operations.
3. **Credential Hygiene**: Connection strings are referenced by environment variable name (`url_env = "DRIFT_PROD_URL"`) in `drift.toml`, never stored in plaintext in the repository. Connection strings and passwords are never emitted in logs, error messages, or reports.
4. **TLS by Default**: `verify_tls = true` is enforced by default in `[safety]`.
5. **Explicit Permission Reporting**: Missing metadata permissions produce explicit warnings and `UNKNOWN` object status instead of false positives.
6. **Zero Telemetry**: Drift does not phone home, collect analytics, or require internet access.
