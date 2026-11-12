# Quality & Security Standards — TorDownloader PRO (Rust)

Scope: `F:\PyApps\tordownloaderRust`. Normative words: MUST / MUST NOT / PREFER. Each group cites its source skill. A clean scanner or checklist is not evidence; rules are satisfied only by inspected code and tests actually run.

## 1. Test strategy (testing-patterns, tdd-workflow)

Bottom-heavy pyramid, all offline.
- 70% unit tests in `src/**` behind `#[cfg(test)]`: pure logic, fake HTTP, fake clock, in-memory DB, no real disk.
- 20% integration tests in `tests/`: loopback fixture HTTP server on `127.0.0.1:0`, `tempfile` dir, in-memory SQLite, faked secrets.
- 10% end-to-end: one pipeline test per provider plus one resume test, against the fixture server.
- MUST keep every test green with the network unplugged and no API keys configured.

MUST unit-test without network (table-driven: `#[case]`/array of inputs + one assert helper, one behavior per test):
- Provider JSON -> domain mapping: every DTO field, unknown-field tolerance, absent/null, wrong types, error envelopes. Record trimmed, secret-free response bodies in `tests/fixtures/<provider>/*.json`.
- URL construction/parsing: path+query joining, API-key/hash encoding, magnet-hash normalization (lowercase hex, 40/64), percent-encoding.
- Resume arithmetic: `Content-Range`/`Content-Length` parsing, next offset from partial length, chunk boundaries, 206 vs 200 vs 416 decisions, overshoot/complete detection, no negative or overflowing math.
- Filename/layout rules: every sanitizer branch (§4.4), collision suffixes, extension mapping, truncation that preserves extension, root join.
- Cache keys: stability, invalidation, no cross-provider collision, no secret in key or file name.
- Retry decisions: 429/5xx/connect-timeout/TLS retriable; 400/401/403/404/422 terminal; `Retry-After` honored; jittered exponential backoff bounded; attempt cap; no retry after cancel.
- Token-expiry math (debrid device flow), the redaction function itself, config validation.

MUST test HTTP in exactly two ways:
- Fake `HttpClient` trait impl: proves request shape (method, path, headers, `Range`, auth header) and response handling, including error paths.
- Real `reqwest` against the loopback fixture server: proves transport wiring only (truncated body, bad `Content-Length`, HTML error page, 429 + `Retry-After`).
- MUST NOT contact a real provider, use a real key, or depend on internet in any test; no `#[ignore]` as a substitute for a fake.

MUST: property-test (proptest, dev-dependency) the sanitizer (never emits separator, `..`, empty, reserved name, or overlong name), resume arithmetic (any prefix length in `0..=total` yields a valid next range), and cache-key stability. MUST inject `Clock`, `IdGen`, `Sleeper`, and jitter source into all time/random-dependent components; MUST NOT call `Utc::now()`, `SystemTime::now()`, or `rand` inside logic under test.

Integration MUST prove end-to-end: resolve -> enrich -> queue -> download (first attempt writes a partial, resume sends `Range` and appends at the exact offset, no gap and no duplicated bytes) -> integrity check -> atomic rename to the final path -> DB row `completed` with correct size/path. Also prove: crash restart resumes from the on-disk partial and reconciles DB state; integrity failure leaves no final file and records `failed`.

## 2. TDD workflow and mandatory seams (tdd-workflow)

Red-Green-Refactor, one behavior per cycle; MUST watch the test fail for the right reason before writing code. Build order for the download engine (dependency-first):
1. Pure planning: resolve result -> download plan (URL, headers, expected size, target path).
2. `Range` request construction and `Content-Range` parsing.
3. Sink/write arithmetic (position, truncate, complete).
4. Retry/backoff as a pure function.
5. Download state machine transitions (pending/running/completed/failed/cancelled/paused).
6. Repository writes against in-memory SQLite; assert the final row, not SQL strings.
7. Orchestrator wiring; end-to-end test last.

MUST introduce these seams during RED, not after: `trait HttpClient` (status, headers, byte stream), `trait Clock`, `trait FileSystem`/`FileSink` (create-temp, write-at, len, sync, rename, remove, exists), `trait SecretStore`, `trait Repository`, `trait Sleeper`/`Backoff`, `trait IdGen`. Production impls (reqwest, `std::fs`, rusqlite, OS credential store) stay outside logic modules; tests build only fakes and MUST assert observable behavior, never mock call counts. Bug fix starts with a failing regression test. Refactor MUST keep tests green and land separately from behavior change. UI markup/CSS is exempt from TDD; its state and wiring are not.

## 3. Review gates — a diff MUST pass all (code-review-checklist, code-review-and-quality)

- Correctness: implements the named spec section; error paths tested; boundaries (empty, absent, zero, huge, unicode, 4 GB+ sizes) covered; no off-by-one in ranges or lengths.
- Errors: typed `thiserror` errors in library code; `anyhow` only at binary/UI edge; no swallowed `Err` (`let _ =`, `.ok()`); no catch-all that hides a security failure; user messages leak no internals.
- Secrets: none in code, tests, fixtures, logs, DB, or panic text; keys only via `SecretStore`; any diff touching secrets, crypto, egress, or paths gets an explicit security review.
- Async: no blocking call on the async runtime (`std::fs`, rusqlite, `thread::sleep`) except inside `spawn_blocking`; no `reqwest::blocking`; no lock held across `.await`; cancellation honored in every loop and body stream.
- `unwrap`/`expect`/panic: MUST NOT appear on any path reachable from network, disk, DB, or UI input; `expect("invariant: ...")` only for statically provable invariants; `unwrap_used`/`expect_used`/`panic` denied outside tests.
- Paths: every remote-derived path goes through the §4.4 sanitizer and is re-checked against the download root after canonicalization; no `format!` path joins.
- Atomic writes: temp file in the destination directory -> write -> `sync_all` -> atomic `rename`; a partial file is never visible at the final path.
- Verification: tests in the same diff; `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` green; no test disabled without a linked issue.
- TODO/FIXME: MUST carry an issue id and owner; `todo!`/`unimplemented!` never on a reachable path; no dead code or commented-out blocks.
- Architecture: no new dependency in a feature diff without §4.7 review; feature logic stays out of shared modules; files stay under ~1000 lines; refactors are separate commits from behavior changes.
- Findings labeled Critical / Required / Nit; nothing merges with a Critical open.

## 4. Security and hardening (security-and-hardening, vulnerability-scanner)

4.1 Threat model (write it in the spec, not the code): assets are the TorBox, Real-Debrid, TMDB, and Jackett keys, the OAuth tokens, the download root, and the SQLite DB. Trust boundaries are provider HTTP responses, torrent/magnet names, remote file paths, CDN/redirect URLs, DB rows, and the config file. Every auth, parse, and integrity error MUST fail closed (deny/abort, never continue).

4.2 Secret storage decision rule
- API keys and OAuth access/refresh tokens MUST live in the Windows Credential Manager through `SecretStore`; SQLite stores only non-secret config plus an opaque credential reference.
- MUST NOT persist a plaintext secret in SQLite, logs, crash reports, telemetry, `Debug` output, or clipboard-without-user-action. If no credential backend exists, encrypt with AEAD using a random key kept in the OS store — never a compiled-in key.
- Secret type MUST redact in `Debug`/`Display`/`Serialize` (fixed placeholder, never a prefix of the value); redaction MUST also cover query strings, `Authorization` headers, and provider error bodies.
- Install a panic hook that redacts; never log full URLs with query strings; UI shows masked values only.

4.3 Egress
- TLS only: reqwest with rustls, `https_only(true)`; MUST NOT disable certificate or hostname verification; no insecure mode in release builds.
- Redirects: capped (<=5), https->https only (downgrade is a hard error), re-validate each hop, strip `Authorization` when the host changes.
- Treat every URL from JSON as untrusted: reject `file:`, `data:`, non-https, userinfo, and non-standard ports; bound body size and total time; no user-controlled proxy.
- Explicit connect/read/idle timeouts everywhere; detect stalls via progress timeouts, not a fixed total-download wall clock.

4.4 Untrusted names and paths (Windows)
- Sanitize every remote-derived name to ONE component: reject/replace `/ \ : * ? " < > |`, control chars `0x00-0x1F`/`0x7F`, trailing dots/spaces, and `.`/`..`.
- Reject reserved device names case-insensitively (`CON PRN AUX NUL COM1-COM9 LPT1-LPT9`, also with extensions); reject empty results, leading `-`, and case-only duplicates within one directory.
- Length caps: component <=255 UTF-16 units, path <=260 unless the deliberate `\\?\` extended form is used; truncate preserving the extension.
- Join under the configured download root, then canonicalize and require `starts_with(root)`; MUST NOT follow symlinks/junctions/reparse points, create UNC paths, or use drive-relative `C:foo`.
- Archive extraction (if enabled): reject absolute, traversal, and `..` entry names; cap entry count and total uncompressed bytes; reject symlink/hardlink entries; extract into a fresh temp dir inside the root, then rename.
- Decoded bodies (`Content-Encoding`) count against the same byte caps; caps apply before buffering.

4.5 No code execution
- MUST NOT spawn a shell, `cmd`/`powershell`, `std::process::Command`, an "open with" handler, or load a dynamic library on remote data; no format-string or env-var writes from remote data.
- `#![forbid(unsafe_code)]` in library crates; writes are confined to the download root and app data dir.

4.6 Download integrity
- Treat remote bytes as hostile: reject `text/html` error pages and truncated bodies; compare bytes written against `Content-Length`/`Content-Range` total; verify any provider-supplied size/hash before finalize.
- Resume sends `Range` plus `If-Range`: a 200 means the server ignored the range (restart at 0), a 416 means complete-or-grown (verify size, never append blindly).
- On any mismatch: delete or quarantine the partial, record `failed` with a reason, never rename to the final path. Re-verify final size after restart.

4.7 Dependencies and supply chain (vulnerability-scanner A03)
- This rewrite exists to remove npm's transitive-dependency surface; MUST NOT recreate it. Justify each crate: necessary, maintained, audited, license-compatible, prefer rustls/ring over OpenSSL.
- `Cargo.lock` committed; versions pinned with `default-features = false` and explicit features; no git/path deps in release; review any crate with a `build.rs`, `links`, or unfamiliar proc-macro; no duplicate major versions.
- CI MUST run `cargo deny check advisories bans licenses sources` (or `cargo audit`) and fail on any unwaived advisory; waivers are time-boxed with a linked issue and reachability note.
- No secrets in CI logs; reproducible release build; checksums published. MUST NOT re-introduce shell-outs to `curl`/`yt-dlp`/`7z` from the Electron era.

## 5. Spec-driven port and definition of done (spec-driven-development)

- Each module MUST map to a port-spec section (objective, boundaries, success criteria) before implementation; ambiguity is resolved by updating the spec, not by guessing.
- Every spec acceptance criterion MUST become a Given/When/Then test named `given_<state>_when_<action>_then_<outcome>`; a criterion without a test is unfinished work.
- The spec MUST record commands, module layout, error taxonomy, secret-storage decision, and threat boundaries; update the spec before changing behavior.
- Success criteria MUST be testable facts (e.g. "resume continues at byte N", "no final file after integrity failure"), not adjectives.
- Definition of done per module: spec section linked; offline unit tests; pipeline integration test; clippy + fmt + deny green; secrets/paths/egress review done; no TODO; public items documented; an ADR for any new dependency or storage decision.

## Review red lines (max 12)

1. A plaintext key or token in code, DB, fixture, log, or panic output.
2. `unwrap`/`expect`/panic on a network, disk, DB, or UI-input path.
3. Blocking I/O or `thread::sleep` on the async runtime without `spawn_blocking`.
4. Remote-derived path used without sanitizer plus root-containment check.
5. Non-atomic write that can leave a partial file at the final path.
6. `http://`, disabled TLS verification, or shell/`Command`/opener execution.
7. Archive extraction without traversal, entry-count, and size caps.
8. New behavior with no test, or a test that was never seen failing.
9. Disabled test, or `todo!` on a reachable path, with no linked issue.
10. New dependency with no justification, unpinned features, or an open advisory.
11. Secret material routed through `Debug`/`Display`/serialization.
12. Retry loop without cap, backoff, jitter, or cancellation.
