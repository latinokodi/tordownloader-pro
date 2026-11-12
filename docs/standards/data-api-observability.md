# Data, API & Observability Standards — TorDownloader PRO (Rust)

Scope: outbound HTTP to TorBox, Real-Debrid, TMDB, Jackett-style indexes and subtitle services;
debrid CDN downloads; SQLite persistence; telemetry. Rules are mandatory unless marked PREFER.
Endpoint paths and JSON field names come from the API-extraction task — this file defines only
*how* they are handled. Do not invent fields here.

## 1. HTTP client: one client, explicit policy (api-design-principles)

- MUST construct exactly one `reqwest::Client` at startup, shared as `Arc<Client>`. MUST NOT build
  a client per request, per provider, per retry, or use `reqwest::get()`.
- Builder MUST set `connect_timeout(10s)`, `timeout(30s)` for metadata calls, `pool_idle_timeout(90s)`,
  `tcp_keepalive(60s)`, and `user_agent("TorDownloaderPRO-Rust/<CARGO_PKG_VERSION> (Windows)")`.
  Media downloads MUST set per-request `.timeout(None)` on the streaming call — not a second client.
- MUST wrap each outbound call in an outer `tokio::time::timeout` (metadata 30 s, transfer status 15 s,
  download connect/first-byte 60 s) so a stalled body cannot pin a download slot indefinitely.
- MUST retry only idempotent operations (`GET`, `HEAD`, plus `DELETE` only where the provider contract
  documents it) and only on connection error, connect/read timeout, 408, 429, 500, 502, 503, 504.
- MUST NOT retry state-mutating `POST`/`PUT`/`PATCH` (create/delete transfer, account changes) unless
  the provider contract is proven idempotent; surface the error to the transfer record instead.
- Retry policy: max 4 attempts, base 500 ms doubling to 1/2/4 s, cap 30 s, full jitter
  (`sleep = rand(0..=base)`); honor `Retry-After` (seconds or HTTP-date) as a floor; stop at the budget.
- Status handling MUST be explicit per class — never `error_for_status()` alone:
  - `401` → drop cached token, perform one refresh/re-auth, retry once; a second 401 stops the
    operation and marks the provider `AuthRequired`.
  - `403` → MUST NOT retry; classify as entitlement/region/ban; surface the provider message verbatim.
  - `404` → terminal for that resource; no retry; mark the local record missing rather than retrying.
  - `429` → back off from `Retry-After`, decrement that provider's budget, retry within the attempt cap.
  - `5xx` → retry per policy; on exhaustion emit `ProviderUnavailable`, fail the step, keep history intact.
  - `3xx` → MUST NOT silently follow redirects on authenticated provider calls; CDN redirects are
    expected and may be followed for the download leg only.
- Rate limiting MUST be per provider (`tokio::sync::Semaphore` or token bucket held for the whole
  request), never one global limiter: a slow TorBox call MUST NOT stall TMDB or a subtitle fetch.
- Each provider module MUST return a typed error enum (`Auth`, `RateLimited { retry_after }`,
  `NotFound`, `Server`, `Transient`, `Protocol`); MUST NOT leak `reqwest::Error` into DB or UI layers.
- Downloads MUST use `bytes_stream()` into a `BufWriter` with a bounded channel (64–256 KiB chunks)
  so slow disk applies backpressure. MUST NOT call `bytes()`/`text()` on a media URL.
- Resume MUST be `GET` with `Range: bytes=<offset>-`; only `206 Partial Content` confirms a resume.
  `200` means the server ignored Range → truncate and restart from zero. `416` → re-verify the remote
  length/`ETag` before deciding "already complete" vs "changed".
- Persist the resume offset only after the chunk is flushed; before resuming, re-check `Content-Length`
  and `ETag` (or provider equivalent) and restart from zero when they differ.
- MUST validate before acting: verify `Content-Type` is the expected JSON (never an HTML login/error
  page), then deserialize into the typed struct. A parse failure is a `Protocol` error with a truncated,
  redacted body excerpt — MUST NOT fall back to `Default` or partial values.

## 2. API contracts and serde modelling (api-contract-testing)

- Every provider response MUST be a dedicated `serde` struct in its provider module; MUST NOT pass
  `serde_json::Value` beyond the parse boundary, and MUST NOT deserialize into shared domain types.
- Add `#[serde(default)]` to optional/array/collection fields and `#[serde(alias = "...")]` where the
  real API is inconsistent (casing, `id` vs `hash`, numeric-as-string). Keep aliases only for variants
  observed in fixtures; delete stale aliases when a provider version is dropped.
- Model absent-vs-null explicitly: `Option<T>` for nullable, `#[serde(default)]` for missing. MUST NOT
  use a sentinel (`0`, `""`) to mean "unknown".
- Inconsistent envelope handling MUST be normalized at parse time into an internal `Result`-like enum
  (`Ok(payload)` / `ProviderError { code, message }`) so callers never inspect raw status or raw JSON.
- Tests MUST run against committed fixtures under `tests/fixtures/<provider>/` with `include_str!`/
  `include_bytes!`; the suite MUST pass with no network access. MUST NOT add live-API tests to `cargo test`.
- Each provider fixture set MUST include: happy path, empty collection, missing required field, explicit
  `null`, unknown extra field (must still parse), and an error envelope plus an HTML-instead-of-JSON body.
- Schema-drift strategy: on `Protocol` error in production, log the provider, endpoint, status and a
  redacted body hash/excerpt, and emit a `schema_drift` warn event. MUST NOT auto-coerce unknown shapes.
- When a field is renamed upstream, add the alias + a fixture in the same PR; keeping both spellings is
  preferred over silent breakage. Record fixture provenance (date, app version) in a sibling `README`.
- Request serialization MUST also be tested: assert the exact query/body keys the provider expects,
  since a wrong key is as breaking as a wrong parse.

## 3. SQLite: pragmas, migrations, transactions (database-design, database-migration)

- Apply on EVERY connection open, before any statement: `journal_mode = WAL` (persistent, set once),
  `busy_timeout = 5000`, `foreign_keys = ON`, `synchronous = NORMAL`, `wal_autocheckpoint = 1000`.
  MUST NOT ship a build where `foreign_keys` is off or WAL is unset — enforce in the open helper + a test.
- rusqlite MUST NOT run on the async runtime: wrap all DB work in `tokio::task::spawn_blocking` with a
  connection owned by that task (or a small `r2d2_sqlite` pool). MUST NOT hold a `Connection` across
  `.await`; MUST NOT share one `Mutex<Connection>` through async handlers. Serialize writes through a
  single writer task fed by an `mpsc` queue.
- Schema versioning MUST use `PRAGMA user_version`; migrations MUST be a const array of numbered steps,
  each applied inside one transaction that also sets `user_version = N`. MUST NOT edit a shipped step:
  append only. Forward-only is acceptable for a desktop DB, but PREFER copying `app.db` to
  `app.db.bak-v<from>` before running steps. Run migrations before the UI becomes interactive.
- Every multi-row write MUST be one transaction (`BEGIN IMMEDIATE` for write paths); MUST NOT leave a
  transfer row half-updated (status, bytes and timestamps change together). Reads that feed the UI MAY
  use a second read connection under WAL.
- Indices MUST be justified by a real query, and the justification recorded as a code comment:
  history list (`ORDER BY created_at DESC`) → `(created_at DESC)`; status-filtered list →
  `(status, created_at DESC)`; dedupe/lookup of a remote entity → `UNIQUE(provider, remote_id)`;
  in-flight resume scan → partial index on non-terminal status. MUST NOT add an index without naming
  its query; verify with `EXPLAIN QUERY PLAN` (no full `SCAN` on the history table).
- MUST NOT `SELECT *` in production paths; list columns explicitly. Store timestamps as UTC epoch
  seconds/millis integers; MUST NOT store local-time strings.
- Settings and secrets live in the settings table (key/value, typed accessors); the session cache is
  in-memory only and MUST be bounded with explicit eviction — it MUST NOT be written to SQLite.

## 4. Performance: what to measure, and the budgets (performance-profiling, performance-optimization)

- Measure before tuning: use `tracing` timings, criterion benches for parsers/serde, `EXPLAIN QUERY
  PLAN` for queries, and a repeatable local harness (loopback HTTP server with a large fixture file).
  MUST NOT change a hot path without a before/after number in the PR.
- Download throughput: 3 concurrent slots MUST each sustain ≥ 90% of the single-connection baseline
  over a 3×200 MiB fixture; per-slot overhead MUST stay < 5% of one core. Chunk 64–256 KiB; no fsync
  per chunk (flush per chunk, `sync_all` on completion only).
- Memory ceiling: process RSS MUST stay under ~150 MiB with 3 active downloads; no full-file buffering;
  the session cache MUST have a hard byte cap (≈50 MiB) or LRU entry cap.
- DB write frequency: MUST NOT write per chunk. Checkpoint progress at most 1 write/second per transfer
  (or every ≥ 8 MiB, whichever is later) plus a final write on completion; coalesce updates in one tx.
- UI progress: MUST debounce/coalesce events to ≤ 10 Hz per transfer (≥ 100 ms) and only on change,
  delivered over a channel (`tokio::sync::mpsc`/watch). MUST NOT re-render per chunk or block the webview
  frame; a frame MUST stay under 8 ms and the UI thread MUST never await network or DB.
- Verify the budget holds under the 3-slot worst case (one slow provider, one 429 backoff, one fast):
  the fast slot MUST NOT drop below baseline throughput.

## 5. Observability: spans, levels, metrics, redaction (observability-and-instrumentation)

- One `download` span per transfer, fields: `provider`, `transfer_id`, `slot`, `bytes_total`, `attempt`.
  Child spans: `debrid.resolve`, `http.request` (`http.method`, `http.status`, `retry_count`,
  `duration_ms`), `file.write`, `db.persist`. Names snake_case `component.operation`.
- Every log line MUST carry `transfer_id` (or `request_id`), `provider`, a stable snake_case `event`
  name, and structured fields — MUST NOT use string interpolation or prose-only messages.
- Levels: `error` = invariant broken / user action needed (auth dead, disk full, DB corrupt);
  `warn` = degraded but handled (retry succeeded, 429 backoff, fallback used); `info` = lifecycle
  milestones (transfer started/completed/failed, migration applied, login ok); `debug` = per-request
  detail (off by default in release); `trace` = per-chunk (never on by default).
- Metric vs log: metrics only for aggregates with bounded labels — `provider_calls_total{provider,outcome}`,
  `http_request_duration_seconds{provider,status_class}`, `download_bytes_total{provider}`,
  `db_write_duration_seconds`, `active_slots`. Logs and spans carry the per-event narrative.
- MUST NOT use `transfer_id`, torrent hash, info hash, URL, or error text as a metric label
  (cardinality); export latency as a histogram and read p50/p95/p99 — never an average only.
- Redaction MUST cover: provider API keys (TorBox, Real-Debrid, TMDB, subtitle services), `Authorization`
  and cookie headers, signed debrid CDN URLs, magnet links with passkeys, Jackett indexer API keys in
  URL query strings, and absolute user file paths. Wrap secrets in a newtype whose `Debug` prints
  `<redacted>`; the panic hook MUST NOT dump request context.
- MUST NOT log full response bodies, credentials in errors, or entire settings rows. Body excerpts are
  truncated and redacted. PREFER a rotating file via `tracing-appender` plus stdout, with version and
  target tripled at startup.

## 6. Red lines — fail code review on sight (all groups above)

- `.unwrap()`/`.expect()` on network, JSON, filesystem, or DB results (tests and proven invariants only).
- A new `reqwest::Client` per request/retry, or `reqwest::get()` anywhere in `src/`.
- Retrying a state-mutating POST/PUT, or blindly retrying 401/403/404.
- Buffering a media download in memory (`bytes()`/`text()` on a media/CDN URL).
- Holding a `rusqlite::Connection` across `.await`, or `Mutex<Connection>` shared into async code.
- Shipping without WAL, `busy_timeout`, or `foreign_keys = ON`; or with a non-`user_version` schema path.
- Editing an already-shipped migration step or mutating `user_version` outside a migration transaction.
- Adding an index or `SELECT *` with no named query and no `EXPLAIN QUERY PLAN` check.
- Logging a token, API key, auth header, signed URL, or magnet passkey; or printing secrets in errors.
- Per-chunk DB writes or per-chunk UI repaints; or an unbounded/session cache with no eviction.
