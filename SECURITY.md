# Security Policy

## Reporting a Vulnerability

If you discover a security vulnerability in Drift (such as credential leakage in logs, TLS verification bypass, or unintended database write execution), please report it responsibly by opening a private security advisory on GitHub rather than a public issue.

## Security Principles

- Drift is **read-only by default** in v0.1.
- Credentials are read from environment variables and must never be written to logs or reports.
- TLS certificate verification is enabled by default (`verify_tls = true`).
- Zero telemetry and zero mandatory cloud dependencies.
