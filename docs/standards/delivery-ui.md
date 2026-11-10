# Delivery & UI Standards — TorDownloader PRO (Rust/egui)

Normative for every change in this repo. MUST = required, MUST NOT = forbidden, PREFER = default unless justified in the commit/PR body. Skill source cited per section. Behavior parity reference: `docs/port-spec.md` and the original app `F:\PyApps\tordownloaderElectron` (read-only, never edited). UI language is Spanish; code identifiers are English.

## 1. Layout, theme, typography (ui-ux-pro-max)

- Spacing MUST use only the 4px scale: 4, 8, 12, 16, 24, 32, 48. No arbitrary padding values.
- Hierarchy MUST be: left nav rail (Configuración, Buscar, Descubrir, Temporada, Transferencias, Biblioteca, Registros) → screen header (title + one primary action) → scrollable body → status bar (tareas activas, versión).
- Radius MUST be 0; borders 1px `#2A2A2A`; no shadows, gradients, blur or hover effects that shift layout. One primary action per screen; everything else ghost/outline.
- Palette MUST be defined once in `ui/theme.rs` and referenced by token. Screens MUST NOT contain literal hex colors.

```
bg.deep  #0A0A0A   bg.panel #0D0D0D   bg.card #111111   bg.input #0D0D0D
border   #2A2A2A   border.focus #FFC107
accent   #FFC107   accent.hover #FFD54F   success #4AF626   danger #FF2A2A
text.heading #EAEAEA   text.main #E0E0E0   text.muted #888888
```

- Body-text contrast MUST be ≥4.5:1; `text.muted` is for labels/secondary data only, never for errors. State MUST NOT be color-only: always color + Spanish label.
- Fonts: UI = Segoe UI (system; no bundled font); data/IDs/logs = JetBrains Mono. Sizes in egui points: 11 caption/label (uppercase), 13 body, 15 row/card title, 20 screen title, 28 KPI. MUST NOT go below 11pt. Line height ≥1.35.
- Percentages, speeds, ETAs, sizes and hashes MUST be mono, right-aligned, tabular.

## 2. Transfer row contract (ui-ux-pro-max)

- Each row MUST show: name (elided, full text on hover), service badge (TorBox/RD), estado, % entero, progress bar, velocidad, ETA, semillas (torrents), fase nube + fase local, and its action (Cancelar / Abrir destino + Eliminar / Reintentar).
- Tabs MUST be Activos · En cola · Fallidos · Completados with counts; failed rows stay visible until removed or retried, and MUST show the failure reason inline.
- Progress MUST be determinate 0–100 and monotonic per transfer; indeterminate ONLY when the total is unknown (conversión de magnet) and MUST carry the text "Convirtiendo magnet…". A bar MUST NOT move without new data.
- Speed MUST be a 3–5 s rolling average in human units (`12,4 MB/s`, `1,2 GB`); ETA MUST be `mm:ss` only when speed > 0 and remaining is known, else `—`; MUST NOT display `0` or `∞` as live values.
- Queue order MUST be stable across refreshes; "Abrir destino" MUST be disabled with a tooltip when the file no longer exists.
- PREFER one dense table row per transfer over stacked cards; on narrow windows collapse secondary columns into an expandable details row.

## 3. Window, DPI, repaint, threading (ui-ux-pro-max)

- Window MUST default to 1280×800 logical, min 1024×640, resizable; size/position MUST persist and be clamped to the active monitor work area on restore (multi-monitor, DPI change).
- Sizing MUST be in egui points; MUST NOT hardcode physical pixels. Verify 100/125/150/200% and a mixed-DPI two-monitor setup.
- Repaint MUST be event-driven: `request_repaint()` only on input/state change; while transfers are active use `request_repaint_after(Duration::from_millis(250))`; with nothing running the app MUST NOT schedule repaints (no busy loop). A finished background task MUST wake the UI via a cloned `egui::Context`.
- The UI thread MUST NOT perform network, file, DB or blocking work, `std::thread::sleep`, `reqwest::blocking`, long rusqlite queries, or blocking channel reads. All I/O in tokio tasks; UI drains its channel once per frame.
- Background tasks own state and publish immutable snapshots (`Arc<Snapshot>` via `watch`, or delta messages over `mpsc`); the UI renders snapshots and sends commands back. The UI MUST NOT mutate task state directly; rendering MUST be a pure function of snapshot + local widget state, O(visible rows) per frame.
- Long lists (Biblioteca, Registros) MUST virtualize with `ScrollArea::show_rows`; logs use a bounded ring buffer (≤2000 lines).

## 4. Keyboard & focus (ui-ux-pro-max)

- Tab order MUST match visual order; focus ring MUST be visible (2px accent). Enter = primary action; Esc = close modal/cancel edit; Ctrl+F = focus search; Space = toggle selection; Delete MUST require confirmation.
- Click targets MUST be ≥32pt high (desktop); rows ≥40pt. Icon-only controls MUST have tooltip + accessible label.
- Modals MUST trap focus, close on Esc, and default to the non-destructive action.

## 5. Async feedback & Spanish microcopy (ux-feedback)

- Every async surface MUST implement all four states: cargando, vacío, error, éxito. Partial failure MUST stay local to the affected row, never blank the screen.
- Loading MUST disable the trigger and change its label ("Agregando…"); spinner/skeleton only after 300 ms; space MUST be reserved so layout does not jump.
- Empty states MUST say what is missing plus the next action ("Sin transferencias todavía. Busca una serie y elige qué descargar.").
- Errors MUST state three things in one line: qué pasó, qué hacer, dónde ("No se pudo agregar el episodio 3: el enlace está caído. Elige otro resultado y toca Reintentar."). MUST NOT show only HTTP codes, stack traces or "Error desconocido".
- Success MUST be confirmed (toast ~3 s + persisted row/tab state change). One toast at a time; a new one replaces the old.
- Double-submit MUST be impossible: disable while in-flight, plus a guard key (episodio + info-hash / magnet) and an idempotency check before adding. Duplicate magnets MUST be added exactly once.
- Destructive actions (eliminar transferencia, limpiar completados, borrar de biblioteca) MUST confirm naming the object and default to Cancelar; MUST offer Deshacer when genuinely reversible.
- Progress/ETA honesty: values MUST derive from observed bytes; data older than 10 s MUST be marked stale ("sin datos") instead of appearing live; MUST NOT interpolate fake movement.
- Microcopy MUST use informal `tú`, imperative mood, and Spanish domain terms (descarga, cola, semillas, enlace magnet, temporada, episodio). MUST NOT leak English jargon or raw API state names into UI text.
- Season picker rows MUST show `E## · nombre`, a dropdown of candidate files (`título · indexer`), Omitir/Incluir, and status. A failed add MUST keep the modal open, show the error inline, keep the dropdown enabled with the remaining files, and offer Reintentar: retry MUST pick a different file after a persistent failure and MAY reuse the same file once for transient errors (rate limit/timeout). An episode MUST NOT be silently skipped.
- Bulk add MUST show `Agregando X/Y` and finish with `N/M episodios agregados`, distinguishing agregado / ya en cola / error per row.

## 6. Documentation (documentation-templates)

- Required files: `README.md`, `ARCHITECTURE.md`, `SECURITY.md`, `CHANGELOG.md` (Keep a Changelog), `docs/port-spec.md` (paridad funcional original→Rust: pantallas, estados, comportamientos), `docs/standards/`.
- README MUST contain copy-paste commands for build, run (`start.ps1`), tests, release exe and the proxy requirement, plus Rust 1.93 / `x86_64-pc-windows-msvc` / edition 2024.
- Every doc MUST start with one H1, use H2/H3 hierarchy and sentence case, fenced code with a language, tables for configuration, and one topic per section.
- README, ARCHITECTURE and CHANGELOG MUST link `docs/port-spec.md`; user-visible behavior changes MUST update CHANGELOG and port-spec in the same commit.
- Docs MUST NOT contain secrets (TorBox/RD keys, cookies, tokens), personal absolute paths (`C:\Users\<nombre>`), machine-specific config or invented licenses; use `<ruta>` placeholders. Prose is English; quoted UI strings stay Spanish.

## 7. Git (git-advanced-workflows)

- One logical change per commit; it MUST compile and pass tests; MUST NOT mix refactor with feature. Read `git diff --cached` before committing and stage explicit paths, never blind `git add -A`.
- Subject MUST be `tipo(ámbito): resumen` — imperative, ≤72 chars, no trailing period; body MUST explain why and the trade-off. Types: feat, fix, refactor, perf, docs, test, build, chore.
- `main` MUST stay releasable; work in `feat/<área>` or `fix/<slug>`; rebase local commits and use `--force-with-lease` only on your own branch; MUST NOT rewrite shared history.
- A release MUST come from green `main`: bump `Cargo.toml`, add the CHANGELOG entry, create annotated tag `vMAJOR.MINOR.PATCH`, then `cargo build --release --locked`; artifact `dist\TorDownloaderPRO-v<version>-x64.exe`. Tag version MUST equal the Cargo version; published tags MUST NOT be moved or deleted.
- MUST NOT commit: `target/`, `dist/`, `*.db`/`*.sqlite*` (+`-wal`/`-shm`), tokens or config with debrid keys, `*.exe`, logs, editor junk. `.gitignore` MUST cover these before the first commit; `Cargo.lock` MUST be committed.
- History MUST stay reviewable: small diffs, no drive-by formatting, and the affected port-spec section cited in the body for behavior changes.

## 8. PowerShell / Windows shell (powershell-windows; windows-shell-reliability)

- `start.ps1` at the repo root MUST be the single documented entry point: `.\start.ps1`, `-Release`, `-NoBuild`, `-Dist`; it MUST resolve everything from `$PSScriptRoot` with `Join-Path` and contain no personal absolute paths.
- It MUST set `Set-StrictMode -Version Latest` and `$ErrorActionPreference = 'Stop'`, wrap work in try/catch, check `$LASTEXITCODE` after every native command, and exit 0 / 1 (build) / 2 (toolchain) / 3 (launch).
- Execution policy MUST be handled at invocation, not by mutating the machine: document `powershell -ExecutionPolicy Bypass -File .\start.ps1`; MUST NOT call `Set-ExecutionPolicy` machine-wide.
- Builds MUST be deterministic: pinned toolchain (`rust-toolchain.toml`), `cargo build --release --locked`, a short `CARGO_TARGET_DIR`, then copy the exe to `dist\`; no ad-hoc cargo flags.
- This environment needs an HTTP proxy for crates.io: the script MUST require `$env:HTTP_PROXY`/`$env:HTTPS_PROXY` (or `-Proxy`) and fail fast with an actionable Spanish message; it MUST NEVER embed proxy credentials.
- Paths MUST be quoted (`& "C:\..."`), full cmdlets used in scripts (`Remove-Item`, not `del`), and no aliases. Nulls MUST be checked before `.Count`/`.Length`.
- Console MUST be UTF-8 (`[Console]::OutputEncoding = [Text.UTF8Encoding]::new()`, `$OutputEncoding`); cargo output MUST NOT be parsed unless `--message-format=json`; markers are `[OK]/[!]/[i]`, never emoji.
- Long paths: keep repo + target under ~180 chars and prefer a short `CARGO_TARGET_DIR`; use `\\?\` only as a documented workaround.

## Review red lines

1. Blocking network/DB/file work, or `sleep`, on the UI thread.
2. Unconditional `request_repaint()` loop while idle.
3. Literal colors or font sizes outside `ui/theme.rs`.
4. Async action without an in-flight disabled state (double submit possible).
5. Failed per-episode add with no inline error and no different-file retry path.
6. Fabricated or stale progress/ETA presented as live.
7. Secrets or personal absolute paths in docs, commits or scripts.
8. Committed `target/`, `dist/`, DB files, keys or `.exe`.
9. `start.ps1` with hardcoded user paths, missing `$ErrorActionPreference`, unchecked `$LASTEXITCODE`, or unquoted paths.
10. Tag whose `vX.Y.Z` differs from `Cargo.toml`, or a moved published tag.
