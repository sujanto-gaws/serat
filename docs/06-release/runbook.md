# Deployment Runbook
## Pre-flight checklist

- Third-party notices are current: `docs/06-release/THIRD-PARTY-NOTICES.md` lists every licence file in the webview bundle (`cd app && npm test` checks it) and its section 2 open items are closed or accepted by the lead (NFR-SEC-07).
- **`INDEX_VERSION` is 20 or higher** in the first release that contains task #400 (a parser that fails on one note, and corrected table positions). #400 changed what is derived from unchanged notes without raising the version, on this condition only (architecture.md §3.1.2, *Ruling (task #402)*; ADR-0002). Remove this line after that release.
## Deploy steps
## Smoke tests
## Rollback (see rollback.md)
