# Rust Core Standards — TorDownloader PRO (Rust rewrite)

Applies to all `src/**`: Rust 1.93, `x86_64-pc-windows-msvc`, tokio + reqwest + rusqlite (`bundled`) + serde + Tauri 2 + thiserror/anyhow + tracing. The frontend is static HTML/CSS/JS (no npm, no bundler).
`MUST` = review blocker. `PREFER` = default; deviation needs a one-line PR rationale. Only the Lead approves edits to this file or Cargo.toml.

## 1. Layout and module boundaries

- MUST keep `src-tauri/` (IPC bridge only), `ui/` (static webview frontend) and `src/` (pure domain + orchestration + adapters).
- Dependency direction is one-way: `ui -> src-tauri -> app -> core`, `infra -> core` (implements ports), `src-tauri` wires everything. `core` MUST NOT import reqwest, rusqlite, tauri, tokio, or tracing.
- Every no-I/O decision lives in `core`: queue slot assignment, pause/resume state machine, Range/offset math, retry/backoff schedule, error classification, Jellyfin path rendering, filename sanitizing, subtitle pairing, settings precedence.
- Ports are declared in `core/ports.rs` (`Clock`, `HttpTransport`, `DebridService`, `MetadataSource`, `TransferStore`) and implemented in `infra`; `app`/`ui` depend on port types, never concrete clients.
- Provider DTOs live beside their provider module and may derive `serde`; DTO -> domain conversion is `TryFrom` at the provider boundary; a DTO MUST NOT appear in `app`, `ui`, or DB signatures.
- Cross-provider orchestration happens only in `app`; a provider module MUST NOT call another provider (TorBox never calls TMDB/Jackett). One module owns each API's base URL, auth, rate limit, and error mapping.
- `app` exposes only `AppCommand` (mpsc) and `AppSnapshot` (watch) to `ui`; `ui` imports nothing from `infra`.
- Split a file at ~400 lines or a module dir at ~7 files; split a function at ~40 lines; nesting deeper than 3 levels MUST be extracted. (architecture-patterns; architecture)

## 2. Code shape

- Names are domain nouns/verbs (`Transfer`, `DebridAccount`, `QueueSnapshot`, `resolve_stream`); ban `Manager`, `Helper`, `Util`, `Data`, and `Info` suffixes.
- Max 3 parameters; more becomes a named struct (`DownloadRequest`, `SearchQuery`). No boolean flag parameters; no `Option<Option<T>>`; return a typed enum instead of `bool` plus out-param.
- Comments explain why (provider quirk, Windows rename lock, resume rationale); delete commented-out code; every TODO names an owner and issue.
- No `unsafe`; no `#[allow(dead_code)]` parking-lot code; no wildcard `use` outside `#[cfg(test)]`. (clean-code)

## 3. Error taxonomy

- `thiserror` enums in `core`/`infra`: `ConfigError`, `AuthError`, `HttpError`, `ProviderError`, `TransferError`, `DbError`; `anyhow::Result` only in `main.rs` and top-level task runners — never in a `core`/`infra` public signature or stored in state.
- Every domain error has `fn retry_class(&self) -> RetryClass` (`Retryable`, `RetryAfter(Duration)`, `Permanent`), matched exhaustively so a new variant cannot compile without a classification.
- Retryable: transport connect/reset/timeout, DNS failure, 408/429/5xx (except 501/505), truncated or empty body, 206 outside the requested range, SQLite `Busy`/`Locked`.
- `RetryAfter`: 429/503 carrying `Retry-After`; the queue waits that exact delay and does not consume an attempt.
- User-actionable permanent: 401/403 (expired token, plan/insufficient), 404, provider 400/422 for bad magnet/hash/link, invalid API key, disk full, permission denied, unusable path, unsupported file.
- Cancellation is not an error: model it as an explicit outcome (`TransferError::Cancelled`), return before retry, do not increment failure counters or show a failure toast.
- Centralize `classify_status(status, body)` per provider and test it with recorded fixtures; `app`/`ui` MUST NOT branch on HTTP status codes or provider error strings.
- Never expose `reqwest::Error`, `rusqlite::Error`, or `serde_json::Error` publicly: convert with `#[from]` inside `infra` and map outward; no `anyhow!("...")` as control flow and no `Err("...".into())`.
- Decode failures carry provider, status, content-type, and <=512 redacted body chars; tokens, cookies, auth headers, and signed URLs are always redacted in `Display`/`Debug`/logs (`ApiToken("***")`).
- User-facing `Display` is short and actionable; developer detail comes from the `source()` chain plus tracing fields. `unwrap()`/`expect()` are banned on network/DB/serde/file results; `expect` only for startup invariants with a message; tests may unwrap.
- Startup failures (DB open, client build, config load) return an error from `main` and exit non-zero; never `panic!` for recoverable configuration. (error-handling-patterns; rust-pro)

## 4. Async, cancellation, timeouts

- One tokio multi-thread runtime in the Tauri shell; the UI thread never blocks on tokio. No `block_on` outside tests, no nested runtime, no `std::thread::sleep` — use `tokio::time::sleep`.
- Build one `reqwest::Client` per provider at startup and reuse it; set `connect_timeout`; apply `tokio::time::timeout` per call (search 15s, debrid API 30s, resolve 60s) and a 60s no-progress stall timeout to downloads.
- Cancellation is a `watch`/token checked in `tokio::select!` around every await loop; on cancel flush and sync the `.part` file, persist bytes, drop the handle, then return. Never rely on future-drop for cleanup.
- All rusqlite calls, hashing, directory scans, and `std::fs` work run inside `spawn_blocking`; await the handle and map `JoinError`; never touch `std::fs` in an async hot path.
- No `std::sync::Mutex` guard may live across `.await`; if an async lock is unavoidable use `tokio::sync::Mutex`, but PREFER actor ownership/message passing.
- `tokio::spawn` only with owned `'static` data; track every `JoinHandle` in a `JoinSet` owned by `app`; shutdown cancels, joins with a 5s grace period, then aborts.
- Progress uses a bounded `mpsc` (~256) with `try_send`; drop stale progress when full because the UI reads the latest snapshot — never an unbounded channel for per-chunk events.
- Cap concurrent requests per host (semaphore, ~4); the 3 download slots belong to the queue actor, not to "spawn everything behind a semaphore".
- Backoff is `1s * 2^attempt + jitter`, capped at 60s, max 5 attempts (configurable, <=10); sleep inside `select!` with cancellation so pause is immediate.
- Read download bodies with a `Response::chunk()` loop, never `resp.bytes()` for media; send `Accept-Encoding: identity` so Range offsets stay byte-accurate.
- Resume MUST accept only `206` with a `Content-Range` matching the requested offset; `200` means Range was ignored: truncate and restart at 0. Refuse to splice when `ETag`/`Last-Modified` changed.
- Provider abstractions use generic/`impl Trait` dispatch (`async fn` in trait); if `dyn` is unavoidable return `Pin<Box<dyn Future + Send + '_>>` explicitly. Do not add `async-trait` without Lead approval.
- Downloads have no total-duration timeout by design; only no-progress, user cancel, or disk errors end them. (rust-async-patterns; rust-pro)

## 5. Ownership and shared state

- The 3-slot queue MUST be a single actor task owning `QueueState`: commands via `mpsc::Sender<QueueCommand>`, snapshots via `watch::Receiver<QueueSnapshot>`; UI/DB never lock queue state.
- `Arc` is only for immutable shared handles (config, HTTP clients, `Db`, cancellation token); `Arc<Mutex<Vec<Transfer>>>` is rejected in review.
- Channel choice: `mpsc` for commands, `oneshot` for request/reply, `watch` for the latest snapshot, `broadcast` only for events with genuinely multiple independent subscribers.
- Each active transfer owns its mutable state, file handle, and byte counter; it shares only `Arc<Config>` and a progress sender and reports its terminal result to the actor.
- Status is an enum (`Queued`, `Active{attempt}`, `Paused`, `Completed`, `Failed{class,..}`, `Cancelled`) persisted as stable strings via tested `as_str`/`FromStr`; never persist `Debug` output.
- Pause = cancel the future, persist bytes, free the slot; Resume = fresh future seeking to the persisted bytes; both are covered by state-machine unit tests.
- Scheduling is a pure `core` function `next_slot(state) -> Option<TransferId>`; the actor only applies its decision.
- Session-only caches (metadata, search results, debrid links) live in `app` memory with a TTL; they MUST NOT be written to SQLite and MUST be dropped on exit.
- Types crossing task/channel boundaries are `Send + 'static`; `Rc`/`RefCell`/non-`Send` guards are UI-frame-local and must not escape.
- Shutdown order is fixed: stop accepting -> cancel transfers -> join tasks -> flush DB -> exit; `main` bounds the wait and logs stragglers. (rust-pro; rust-async-patterns)

## 6. HTTP and provider clients

- One module per service (`infra/http/debrid/torbox.rs`, `real_debrid.rs`, `infra/http/tmdb.rs`, `infra/http/jackett.rs`); base URL and auth live there and are constructor-injectable for tests.
- All calls go through the shared `HttpTransport` wrapper (UA `tordownloader-pro/<version>`, timeouts, redaction, status-to-error mapping, retry-by-`RetryClass`); `app` MUST NOT call `reqwest` directly.
- Retry GET/HEAD and Range reads only; POST/PUT/DELETE debrid mutations are never auto-retried unless the operation is explicitly idempotent and documented.
- Third-party DTOs use `#[serde(default)]` for optional fields, never `deny_unknown_fields`, and map unknown enum variants to `Unknown` via `#[serde(other)]`; a new provider field MUST not break a fixture test.
- Log method, host, status, duration, and a redacted path; never log tokens, auth headers, cookies, or full query strings (keys/tokens can live there).
- 401/403 map to `AuthError` with "reconnect account" guidance; 429 to `RetryAfter`; 5xx to retryable; provider JSON error envelopes become typed `ProviderError` variants with fixture tests.
- Follow debrid link redirects only through the wrapper (bounded redirect count, strip auth headers on cross-host redirect); never send the API token to a CDN host.
- TMDB/Jackett parsing is fixture-tested and tolerant of missing/extra fields; no `unwrap` on parsed keys; results normalize into `core::SearchResult` / `core::MediaMetadata`. (error-handling-patterns; rust-pro)

## 7. SQLite persistence (rusqlite bundled)

- A single `Db` in `infra/db` owns `Arc<Mutex<Connection>>`; the mutex is acquired and released strictly inside `spawn_blocking` closures, never across `.await`.
- PRAGMAs at open: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`.
- Migrations are numbered steps tracked by `PRAGMA user_version`, each in one transaction; copy the DB (+`-wal`) aside before migrating; if the file version exceeds the code's, fail startup with the path.
- Schema: `settings(key TEXT PRIMARY KEY, value TEXT NOT NULL)`; `transfers(id TEXT PRIMARY KEY, state TEXT NOT NULL, source_url TEXT, dest_path TEXT, bytes_done INTEGER, bytes_total INTEGER, attempts INTEGER, updated_at_ms INTEGER)`.
- Multi-row writes use an explicit `Transaction`; progress persists at most once per second or per 4 MiB, never per chunk.
- SQL strings exist only in `infra/db`; `Db` returns core structs and no `rusqlite` type escapes the module.
- `Busy`/`Locked` are retryable; corruption or schema mismatch is fatal with an actionable message including the DB path.
- Settings go through one typed `SettingsRepo` (typed getters/setters, defaults in one place); no ad-hoc SQL elsewhere; provider tokens are never logged.
- DB tests use a unique temp-directory file (not a shared `:memory:`), apply migrations, assert round-trips and state strings, then delete the directory. (architecture-patterns; rust-pro)

## 8. UI thread (webview)

- Tauri commands are the only place touching `tauri`; `core` and `app` MUST be testable without a webview.
- `update()` is non-blocking: no `.await`, network, DB, `std::fs`, or blocking channel read; it reads the latest snapshot and drains events with a bounded `try_recv` loop (<=500/frame).
- UI actions send `AppCommand` through an mpsc sender; UI never calls app/infra functions synchronously.
- Call `ctx.request_repaint()` after a command and `request_repaint_after(250ms)` only while transfers are active; idle UI requests no repaints.
- UI-owned state is view state only (window, tabs, dialogs, text buffers); queue and DB stay the single truth, mirrored read-only in `AppSnapshot`.
- Extract validation, sorting/filtering, byte/ETA formatting, and row building into pure `ui/presenters.rs` functions with tests; no `unwrap` in paint code — missing data renders an empty state.
- Colors, spacing, and widget choice come from a small `ui/theme.rs`; no per-call style literals scattered through widgets. (architecture; clean-code)

## 9. Filesystem, Jellyfin layout, Windows

- Build every path with `PathBuf::push`/`Path::join`, never by concatenating separators; tests include Windows-style paths and reserved-name cases.
- Sanitize every title/segment before writing: replace `< > : " / \ | ? *` and control chars, trim trailing dots/spaces, reject `CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`, and cap each component at 255 chars.
- Jellyfin path rendering is a pure `core` function over a validated template; unknown tokens are a startup `ConfigError`, never a per-file panic; template validation is unit-tested.
- Download to a `.part` path unique per transfer, fsync, close the handle, then rename to final; on Windows retry the rename a few times with short waits for AV/indexer locks; never rename over an open handle.
- Respect the configured collision policy (skip / overwrite / rename); never silently overwrite an existing final file.
- Subtitle sidecars are named from the normalized media stem plus language and written atomically; never clobber a sibling language; pairing rules are pure and unit-tested.
- Pre-flight free space when total size is known; `ERROR_DISK_FULL`/access-denied are user-actionable, not retryable.
- Deletions are restricted to app-owned `.part`/temp paths; never delete user media outside the current transfer's own artifacts.
- Use `\\?\` verbatim paths when the computed path may exceed MAX_PATH; compare duplicate targets case-insensitively on Windows. (architecture; clean-code)

## 10. Unit-testability

- These MUST be testable with no network, GUI, or real DB: retry classification/schedule, Range-206/resume decisions, queue slot assignment, pause/resume transitions, Jellyfin template rendering, filename sanitizing, subtitle pairing, settings precedence/defaults, provider DTO parsing, log redaction.
- Inject `Clock` and port fakes; assert on error variants and `RetryClass`, not log text; assert user-facing `Display` only where it is the contract.
- Recorded provider bodies live anonymized in `tests/fixtures/<provider>/` and are the only HTTP input in tests; live smoke tests are `#[ignore]` + env-gated and never run by default.
- Every bug fix starts with a failing regression test (fixture or temp-DB reproduction) before the fix.
- Async tests MUST NOT sleep more than 50ms; control time with the injected `Clock` or `tokio::time::pause()` (requires Lead-approved `tokio/test-util`).
- Persistence tests use one `TestDb` helper with a per-test temp dir, stay parallel-safe, and never touch the user's real settings DB.
- `ui` is exempt from widget tests, but every extracted presenter/reducer is tested; each public `core` function has a test and every error variant has a classification test. (debugging-strategies; clean-code)

## 11. Observability and debugging

- Use `tracing` only; no `println!`/`dbg!`/`eprintln!` in committed code; default `RUST_LOG=info` with documented per-target overrides.
- Span per transfer: `info_span!("transfer", id, provider, attempt, bytes_total)`; annotate HTTP calls with method/host/status/duration and `skip` secrets in `#[instrument]`.
- Level policy: info = lifecycle/stage changes; debug = request/response metadata, ranges, retry reasons; trace = redacted headers only; bodies are never logged at any level.
- Every retry and terminal failure logs once with class, attempt, delay, redacted cause chain, and an actionable hint; cancellation logs at info, not error.
- Reproduce before fixing: capture fixture/log/span, state a hypothesis, bisect with `RUST_LOG=<crate>=debug`; never add sleeps to mask a race. (debugging-strategies)

## 12. Anti-patterns to reject in review

- `Arc<Mutex<QueueState>>` shared with the UI, or any lock guard held across `.await`.
- `anyhow::Result` in a `core`/`infra` public API, or `?` mixing error types without an explicit map.
- `unwrap()`/`expect()` on HTTP, DB, JSON, path, or file results (including "temporary" debug code).
- Blocking `std::fs`, rusqlite, or `std::process` inside async tasks or on the UI thread.
- Unbounded progress channels, per-chunk DB writes, or one DB connection per request.
- Retrying POST/debrid mutations or all 4xx; fixed `sleep` loops instead of classified backoff/`Retry-After`.
- Reading a media body with `resp.bytes()` into memory, or resuming without validating `206` + `Content-Range`.
- Business, API, or path logic inside a Tauri command, or provider-specific HTTP inside `app`.
- String-built paths, unsanitized release titles on disk, or overwriting existing files without a policy.
- Logging tokens/keys/signed URLs or full response bodies.
- Duplicated queue truth across UI, actor, and DB (three sources of truth).
- Detached `tokio::spawn` without tracking, `unsafe`, or `#[allow(dead_code)]` junk. (clean-code; architecture-patterns)

## 13. Definition of done and planning

- One PR = one task with an explicit Verify step; if the diff is not reviewable in ~10 minutes, split it and list dependencies.
- Verify gate (Lead runs it): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --offline`, plus a manual smoke of the touched flow.
- New `core` logic ships with tests; a fix ships with its regression test; no exceptions for "small" changes.
- Public `core`/`app` items get `///` docs stating invariants and error conditions; Windows-specific behavior (rename locks, path limits) is documented at the call site.
- Cargo.toml edits, new dependencies, module-boundary changes, schema migrations, and concurrency-model changes need Lead approval plus a short rationale in the PR.
- No Node/npm files, `package.json`, or JS tooling may be added to this repository. (plan-writing; clean-code)
