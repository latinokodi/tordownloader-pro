# TorDownloader PRO — Behavioral Port Specification (Electron → Rust)

Source: `F:\PyApps\tordownloaderElectron` @ `1.0.24` (read-only inspection; no source modified).
Everything is **derived from code**, not captured. Payload examples are marked
`derived-from-code` and show only fields the code reads.
`UNKNOWN (not evident in code)` = not determinable from source.

## 0. Global constants

| Item | Value |
|---|---|
| userData | `app.setName('tordownloader-pro')` + forced `app.setPath('userData', <appData>/tordownloader-pro)` |
| DB | `<userData>/tordownloader.db`, `journal_mode = WAL` |
| Worker tick | `setInterval(…, 10000)`; renderer refresh `12000` ms |
| Concurrency | `MAX_CONCURRENT_DOWNLOADS = 3` |
| Timeouts | TorBox HTTP `30000` (create/upload `60000`); RD REST `30000`, OAuth `15000`, add torrent `60000`; `.torrent` GET `30000`; metasearch `90000`; TMDB resolve `6000`; sub process kill `60000`; CF fetch `60000` |
| FlareSolverr | port `8191`, `GET /health`, 30 s re-check, 60 s startup wait, `MAX_RESTART_COUNT = 3` |
| CF bridge | `http.createServer` on `127.0.0.1:0`, route `POST /fetch` |
| Updater | `electron-updater`, GitHub `latinokodi/tordownloader-pro`, NSIS x64, `autoDownload=false`, `autoInstallOnAppQuit=false` |

## 1. HTTP API contracts

### 1.1 TorBox
Base `https://api.torbox.app/v1/api`. Headers every request: `User-Agent: TorboxDownloader/2.0`,
`Accept: application/json`, `Authorization: Bearer <token>` (omitted without token), axios `timeout: 30000`.

| Method | Path | Encoding | Params/body | Reply fields read |
|---|---|---|---|---|
| GET | `/user/auth/device/start` | query | `app=TorboxDownloader` | `code`, `device_code`, `success` |
| POST | `/user/auth/device/token` | JSON | `{"device_code":"…"}` | `success`, `data` = token string or `{access_token|token}` |
| GET | `/user/me` | — | — | body (`email`/`username`, `plan`) |
| POST | `/torrents/createtorrent` | form-urlencoded | `magnet`, `seed=0`, `allow_zip=false` | `success`, `data.id`, `data.torrent_id`, `data.hash`, `data.name` |
| POST | `/torrents/createtorrent` | multipart (`form-data` pkg) | part `file` (`content-type: application/x-bittorrent`), `seed=0`, `allow_zip=false` | same |
| GET | `/torrents/mylist` | query | `bypass_cache=true` | `success`, `data[]` |
| GET | `/torrents/mylist` | query | `id=<id>` | `data` array **or** single object |
| GET | `/torrents/requestdl` | query | `torrent_id`, `file_id`, **`token=<token>`** | `success`, `data` = URL string |
| POST | `/torrents/controltorrent` | form-urlencoded | `torrent_id`, `operation` (`Delete`) | raw body |

Item fields read: `id`, `torrent_id`, `hash`, `name`, `files[]` (`id`,`name`,`path`,`size`|`bytes`|`filesize`),
`download_state`, `download_status`, `download_finished`, `download_present`, `progress`.
Error mapping in `TorboxAPI.request` (raw body passed through; `success` is TorBox's own):
`ECONNABORTED` → `{success:false,error:'Timeout',detail:'The request to TorBox timed out.'}`;
HTTP error with body → body verbatim; HTTP error without body → `{success:false,error:'RequestError',detail:<axios msg>}`;
other → `{success:false,error:'UnknownError',detail:String(err)}`. **No 401/403 branch.**
Normalization: `state = download_state || download_status || (download_finished||download_present ? 'completed' : 'unknown')`
(stored back into `download_state`); `progress = 'completed|cached|finished' ? 100 : floor(clamp(Number(v||0), NaN→0, 0<v<=1 → v*100, 0..100))`.
Identity: `id = String(data.id || data.torrent_id || '').trim()`, `hash = String(data.hash || '').trim().toLowerCase()`.

```json
// derived-from-code
{"success":true,"data":{"id":12345,"hash":"aabb…","name":"Show.S01.1080p"}}
{"success":true,"data":[{"id":12345,"hash":"aabb…","name":"Show.S01.1080p","download_state":"completed",
  "progress":100,"files":[{"id":7,"name":"Show/Show.S01E01.mkv","size":1500000000}]}]}
{"success":true,"data":"https://dl.torbox.app/…"}
```

### 1.2 Real-Debrid
OAuth base `https://api.real-debrid.com/oauth/v2`, REST base `https://api.real-debrid.com/rest/1.0`.
Headers: `User-Agent: TorDownloader/2.0`, `Accept: application/json`, `Authorization: Bearer <token>`.
REST always returns `{success:true,data:<body>}` / `{success:false,error,detail}`; mapping:
`ECONNABORTED` → `{'Timeout','Request to Real-Debrid timed out.'}`; `401|403` → `{'AuthError','Real-Debrid token is invalid or expired.'}`;
HTTP error with body → `{'RequestError', body.error || body.error_details || msg}`; else `'RequestError'`/`'UnknownError'`.
OAuth statics instead return `{success, error}` with raw body in `data`.

| Method | Path | Encoding | Params/body | Reply fields read |
|---|---|---|---|---|
| GET | `/oauth/v2/device/code` | query | `client_id`, `new_credentials=yes` | `device_code`, `user_code`, `verification_url` |
| GET | `/oauth/v2/device/credentials` | query | `client_id`, `code` | `client_id`, `client_secret` |
| POST | `/oauth/v2/token` | form-urlencoded | `client_id`, `client_secret`, `code`, `grant_type=http://oauth.net/grant_type/device/1.0` | `access_token`, `refresh_token` |
| GET | `/user` | — | — | `email`/`username`, `type`, `premium` |
| GET | `/traffic` | — | — | body |
| POST | `/torrents/addMagnet` | form-urlencoded | `magnet` | `id`, `uri`; identity `String(data.id)` |
| PUT | `/torrents/addTorrent` | multipart | part `file` | `id`, `uri` |
| GET | `/torrents` | — | — | items `id`,`hash`,`filename`,`name`,`status`,`progress`,`bytes` |
| GET | `/torrents/info/{id}` | — | — | `status`,`filename`,`progress`,`bytes`,`original_bytes`,`links[]`,`files[].id` |
| POST | `/torrents/selectFiles/{id}` | form-urlencoded | `files=1,2,3` | success flag |
| POST | `/unrestrict/link` | form-urlencoded | `link` | `download`, `filename`, `filesize` |
| DELETE | `/torrents/delete/{id}` | — | — | success flag |

`getCredentials` treats `403`/`400` as `{success:false,pending:true,error: body.error || 'Authorization pending'}`.
`refreshAccessToken()` exists but is **never called** — no token refresh anywhere.

### 1.3 TMDB
Base `https://api.themoviedb.org/3`, key as query param `api_key`, `language=es-ES`, UA `TorDownloader-PRO/1.0`;
images `https://image.tmdb.org/t/p` (`w342`/`w780`/`w300`).
- `media-layout.ts` direct `https.get` (6 s): `GET /search/movie|/search/tv?api_key=&query=&language=es-ES&include_adult=false`.
- `tmdb-provider.py`: `GET /trending/movie/week`, `/movie/popular`, `/movie/top_rated`, `/trending/tv/week`,
  `/tv/popular`, `/tv/top_rated`, `/movie/{id}`, `/movie/{id}/external_ids`, `/tv/{id}`, `/tv/{id}/external_ids`,
  `/tv/{id}/season/{n}`, `/search/multi?query=&page=1` (15 s).
- Validate: `GET /configuration?api_key=` (10 s timer): has `images` → ok; `status_code === 7` → `'Invalid API key'`; else `status_message || 'Validation failed'`.
Fields read: `results[0].title|name|release_date|first_air_date`, `poster_path`, `backdrop_path`, `still_path`,
`overview`, `vote_average`, `id`, `seasons[]`, `episodes[]`, `external_ids.imdb_id`, `runtime`, `genres[].name`, `images`.

### 1.4 Metasearch / "Jackett"
**No Jackett HTTP contract exists** (removed; only `package.json` description and i18n still say "Jackett").
Spawns `python <electron>/qbit-plugins/qbit-runner.py` (dev) or `<resources>/qbit-plugins/qbit-runner.exe` (prod);
argv `"<query>"` (batch) or `--stream "<query>"`; env `CF_COOKIE_FILE=<userData>/cf_cookies.json`,
`ELECTRON_CF_PORT=<port>`, `USER_PLUGINS_DIR=<userData>/plugins/engines`; `timeout: 90000` + own 90 s kill → `[]`.
Stdout: batch one JSON array; stream JSON-lines `{"type":"engine_start","engine"}` /
`{"type":"engine_results","engine","results"}` / `{"type":"done","total","results"}` (only `done.results` authoritative).
Result: `{title,size,seeders,peers,link,indexer,info_hash:string|null}`; runner dedups by `info_hash || link`
keeping max `seeders`, sorts seeders desc, sizes rendered `"1.5 GB"|"1.5 MB"|"1.5 KB"|"N B"`.

### 1.5 Local helpers
CF bridge: `POST http://127.0.0.1:<ephemeral>/fetch` `{"url":"…"}` → `200 {"html":"…"}` | `400 {"error":"Missing url"}` |
`502 {"error":"Failed to fetch page"}` | `500 {"error":msg}`; `OPTIONS`→`204`; hidden `BrowserWindow`, polls every 2 s ≤20 times.
FlareSolverr `http://localhost:8191/health` (200 = ready). Plugin updater:
`GET https://api.github.com/repos/qbittorrent/search-plugins/contents/nova3/engines` + per-file `download_url`;
version `/#\s*VERSION\s*:\s*([\d.]+)/i` in first 10 lines; update when `compareVersions(remote,local) > 0`;
writes `<userData>/plugins/engines/<name>.py`.

## 2. Auth flows

**TorBox device**: `authStart` → `GET /user/auth/device/start?app=TorboxDownloader`; UI shows `data.code`, keeps
`data.device_code`; renderer polls `auth-poll` every **`5000` ms** (`window.setInterval`) — no timeout, no attempt cap.
Success = body `success` truthy **and** `data` truthy; token = `data` if string else `data.access_token || data.token`;
persisted as `torbox_token`. Interval cleared only on success; modal close clears it via cleanup.

**Real-Debrid device (one tick does steps 2+3)**: `GET /oauth/v2/device/code?client_id=X245A4XAIBGVM&new_credentials=yes`
(`RD_OPENSOURCE_CLIENT_ID = 'X245A4XAIBGVM'`); UI shows `user_code` + `verification_url || 'https://real-debrid.com/device'`.
Poll every **`5000` ms**: `GET /oauth/v2/device/credentials?client_id=X245A4XAIBGVM&code=<device_code>` →
`403|400` = `pending` (no error toast). On creds: require `client_id` and `client_secret`
(else `'Invalid credentials response'`) → `POST /oauth/v2/token` (device grant) → require `access_token`
(else `'No access token in response'` / `'Failed to get token'`). Persist `realdebrid_token`,
`realdebrid_refresh_token` (`refresh_token || ''`), `realdebrid_client_id`, `realdebrid_client_secret`;
return `{success:true,data:{access_token}}`. No expiry/refresh logic.

## 3. Debrid torrent lifecycle

**Add** (`add-magnet` / `add-torrent-url`): settings → token check (`'TorBox token is not configured'` /
`'Real-Debrid token is not configured'`) → API add → extract id → DB upsert.
Torrent-URL path first `GET <url>` (UA `TorboxDownloader/2.0`), filename from `Content-Disposition`
(`/filename[^;=\n]*=((['"]).*?\2|[^;\n]*)/`, quotes stripped) else last path segment ending `.torrent`
(`decodeURIComponent`), fallback `file.torrent`; then upload as multipart / `PUT /torrents/addTorrent`.
No id → `result.error || result.detail || 'No se pudo obtener el id del torrent'`.
IDs: TorBox `String(data.id || data.torrent_id || '')`, RD `String(data.id)`; `hash` only from `data.hash`
(RD adds never return one).

**"Already exists" rule (exact)**: key = DB `downloads.torbox_id` (UNIQUE), `getDownloadByTorboxId(id)`.
Row exists → `updateDownload(id, { ...(local_status.toLowerCase().startsWith('failed') ? {local_status:'pending'} : {}), service, type, season, episode })`
— re-adding never resets an active/queued/complete row, only re-arms a failed one.
No row → `addDownload({torbox_id, name, status, progress:0, service, type, season, episode})` with
TorBox `status:'pending'` / RD `status:'waiting_files_selection'`; name = TorBox `data.name || 'Pending...'`,
RD `data.filename || data.name || 'Pending...'`; insert is `INSERT OR IGNORE`; then emit `downloads-updated`.
Batch dedupe (season modal, memory only): `okHashes` set of `info_hash` (explicit lowercased or
`/urn:btih:([a-fA-F0-9]{40})/` from magnet). `DIFF_ISSUE`: if `/\bDIFF_ISSUE\b/i` matches `error`|`detail`
**and** service `torbox` **and** `torbox-has-hash` confirms → treated as `present`; else real error surfaced.

**Poll (`pollTorBox`, every 10 s)**: `GET /torrents/mylist?bypass_cache=true` → normalize → id; **skip when no DB
row** (worker never creates rows); `updateDownload(tid,{status:state, progress, name if record.name==='Pending...' && name!=='Unknown'})`;
if `state ∈ ['completed','cached','finished']` and `local_status ∈ ['pending','queued']` and not active/queued →
`local_status='queued'` + enqueue; if `auto_remove_completed` and completed and `local_status==='completed'` →
`controltorrent {torrent_id, operation:'Delete'}` + delete row.
**RD (`pollRealDebrid`)**: `GET /torrents`, state = `status||'unknown'`, name = `filename||name||'Unknown'`; same
skip/update/queue rules; completed = `['downloaded','finished']`. Extra: `magnet_conversion` → one
`GET /torrents/info/{id}` to adopt the real `status` (and `filename` when name is `Pending...`; errors swallowed);
`waiting_files_selection` → `GET /torrents/info/{id}` then `selectFiles(id, files.map(f=>String(f.id)))` (all files,
failure only logged). Auto-remove → `DELETE /torrents/delete/{id}` + delete row.

**Links**: TorBox `GET /torrents/requestdl?torrent_id&file_id&token` → `data` string; 3 tries, backoff `l*2000` ms;
still failing → `TorBox did not return a download link for <file>: <reason>`. RD `POST /unrestrict/link {link}` →
`{download,filename,filesize}`; 3 tries, backoff `attempt*2000`; still failing → link **skipped** (logged), and if all
fail `'All N link(s) failed to unrestrict or download'`; missing `download` → `No download URL returned for link i/n`.
Every URL gated by `isDebridCDN`: hostname equals or ends `.` + one of `dl.torbox.app`, `cdn.torbox.app`, `torbox.app`,
`media.torbox.app`, `tb-cdn.io`, `tb-cdn.cx`, `real-debrid.com`, `rd.nu`; else
`Security: Download URL <url> is not from a recognized debrid CDN.` (constructor throws
`Security: Download rejected. URL <url> is not a recognized debrid CDN domain. This app only downloads via debrid services (TorBox / Real-Debrid) — never via torrents/seeds/P2P.`).

## 4. Download engine semantics

- **Concurrency**: one global gate of `3` in `worker.ts` (`activeLocalDownloads`, `localDownloadQueue` FIFO).
  `enqueueLocalDownload` idempotent per `tid`; `dispatchNextLocalDownload` loops while `active<3 && queue>0`,
  skipping ids that became active; slot released in `finally` then immediate dispatch. Files of one transfer are
  sequential; no per-service/per-file concurrency.
- **Queue order**: FIFO by enqueue order (TorBox polled before RD in the same tick).
- **Retry**: per file/part `for attempt = 1..3`. On `result.success === false`: if `rangeIgnored` and disk size `> 0`
  → accept; else if `attempt < 3` → sleep `attempt*2000` ms, retry with a **fresh** link; else throw
  `Failed to download <file>: <error>` / `Failed to download part i: <error>`. Note double retry: TorBox link fetch
  itself retries 3× (`l*2000` ms) before each attempt.
- **Size verify after success**: `actual === expected` → verified; else if `actual > 0 && attempt >= 2` → accept
  (log `size X vs expected Y — accepting file`); else sleep `attempt*2000` and resume next attempt. `expectedSize === 0`
  → verified immediately.
- **Range resume** (`Downloader.start`): if `expectedSize>0` and dest exists → `cur = stat.size`;
  `cur >= expectedSize` → success now (`bytes_downloaded = cur`); `cur > 0` → `startOffset = cur`; stat error → restart.
  Send `Range: bytes=<startOffset>-`. `GET` stream, `timeout: 60000`, cancel token.
  Status `!== 206` while resuming → destroy, return `{success:false, error:'Range not supported by CDN', bytes_downloaded:startOffset, rangeIgnored:true}`
  and **never truncate** the partial. `totalLength = expectedSize || parseInt(content-length) || 0`;
  write stream `flags:'a'` when resuming. Progress ≤1/1000 ms: `speed = Δbytes/Δt`,
  `progress_percent = totalLength ? min(100, bytes/totalLength*100) : 0`.
  `finish`: `expectedSize>0 && bytes<expectedSize` → failure `Truncated download: got X of Y bytes` (partial kept), else success.
  `416` while resuming → **success**, `bytes_downloaded = stat.size`. Cancel → `{success:false,error:'Cancelled',bytes_downloaded:startOffset}`.
  Other error → `{success:false,error:err.message,bytes_downloaded:startOffset}` (partial kept).
- **Marked failed**: thrown error → `local_status = 'failed: '+err.message`, `local_speed = 0`, row kept (re-addable).
  Terminal errors: `'TorBox returned no downloadable files'`, `'Failed to get torrent info from Real-Debrid'`,
  `'Real-Debrid returned no download links for this torrent'`, `Failed to verify <file>: expected X bytes, got Y`,
  `Download failed for <file>: no data received (X bytes expected)` (RD: `part i`), plus destination errors (§5).
- **Persisted** (throttle 1000 ms RD / 2000 ms TorBox): `local_status`, `local_progress`, `local_speed`, `local_eta`, `local_path`.
  `local_status` strings: `queued`, `Downloading <i>/<n>...`, `Downloading <i>/<n> (intento <k>)...`,
  `Downloading <i>/<n> (<pct>%)`, `completed`, `failed: <msg>`.
  `local_progress`: at attempt start `expectedSize>0 ? floor(partial/expected*100) : floor(i/n*100)`; during stream
  `floor((completedBytes+p.bytes_done)/totalBytes*100)` or `floor(i/n*100 + p.progress_percent/n)`; clamped `0..99`;
  `completed` → `100`. `local_path` = destination **folder**. `formatETA`: `<60s "Ns"`, `<3600 "Mm Ss"`, else `"Hh Mm"`,
  empty when speed ≤ 0 or remaining ≤ 0. `completedBytes += expectedSize || stat.size` per verified file.
- **"Partial"**: on-disk bytes < `expectedSize` (or any bytes when expected unknown) and not verified; always kept for
  Range resume. Never success except: `rangeIgnored` with size > 0, attempt ≥ 2 with size > 0, or HTTP 416 on resume.
- **Cancel**: abort live `Downloader` (axios cancel → `'Cancelled'`), else dequeue, else clear active flag.
  IPC `cancel-download` aborts, deletes the DB row immediately, emits `downloads-updated`, then fire-and-forget cloud delete.
- **Startup resume**: rows with `status ∈ ['completed','cached','finished']` and `local_status` starting `downloading`
  or `=== 'pending'` → set `local_status='pending'` (re-enqueued by next poll). RD `downloaded` is **not** in this list.

## 5. File layout + renaming

**Destination**: `movie → <movies_folder>/<Title (Year)>/`; `series → <series_folder>/<Title (Year)>/Season NN/`;
`type '' → <destination_folder>/<relative path kept>`. Root = `kind==='series' ? (series_folder||destination_folder) : (movies_folder||destination_folder)`;
empty → `'No destination folder configured (set movies/series folders in Settings)'` (worker also throws
`'Destination folder is not configured'`). `titleFolder = year ? \`${title} (${year})\` : title`.
Season = `seasonOverride(DB) ?? parsed.season ?? /\bS(\d{1,2})\b/ on torrent name ?? 1`, formatted
`Season ${String(season).padStart(2,'0')}`. For `movie|series` the torrent-internal path is flattened to its last
component; otherwise `getSafeRelativePath` keeps structure.

**Sanitization (verbatim)**
- `getSafePathPart`: `value.replace(/[<>:"/\\|?*\x00-\x1f]/g, '_').trim().replace(/^\.+|\.+$/g, '') || 'Unknown'`
- `safeSegment`: same replacement, `.trim()`, `replace(/^\.+/,'')`, `replace(/\.+$/,'')`, fallback `'Unknown'`
- `getSafeRelativePath`: `(value||fallback).split(/[/\\]+/)` → `getSafePathPart` → drop empty/`.`/`..` → `path.join`
- **No Windows reserved-name handling** (`CON`,`PRN`,`NUL`,`COM1`…) and **no length truncation** of segments — absent.
  Only cap is the fallback title `cleanToken(raw).slice(0, 60) || 'Unknown'`.

**Regexes (verbatim)**
```ts
const TAG_RE = /1080p|720p|2160p|4k|480p|576p|hdtv|webrip|web-dl|webdl|web|bluray|blu-ray|brrip|h264|h265|x264|x265|hevc|avc|aac|ac3|dts|ddp5|ddp5.1|dd5|dd5.1|atmos|truehd|amzn|atvp|nf|hbo|amazon|itunes|vff|vostfr|multi|dual|lat|latino|spanish|english|dl|extreme|weeds|cakes|megusta|ethel|grace|ntb|tgx|rarbg|eztv|rartv|ion10|glhf|rmteam|playweb|ditr|skst|dkv|dirt|msd|xvid|proper|repack|remux|internal|imax|muxed|opus|flac|aac2|2.0|5.1|7.1/i
const SEASON_EP_RE = /\bS(\d{1,2})[Ee](\d{1,3})\b/
const TEMP_EP_RE   = /\bT(\d{1,2})[Ee](\d{1,3})\b/i          // latino "T2E1"
const YEAR_RE      = /\b(19\d{2}|20\d{2})\b/g
const PAREN_YEAR_RE= /[\[\(]\s*(19\d{2}|20\d{2})\s*[\]\)]/
const GROUP_RE     = /^[A-Z][A-Z0-9]{3,7}$/
const VIDEO_EXT_RE = /\.(mkv|mp4|avi|m4v|mov|wmv)$/i
const SUB_EXT_RE   = /\.(srt|vtt|ass|ssa|sub)$/i
const EP_RE        = /[sS](\d{1,2})[eE](\d{1,2})/
new RegExp(`S0?${season}E0?(\\d{1,3})`, 'i')                  // downloaded-episode scan
```
`TAG_RE` is an array `join('|')` with flag `i` only (**no `g`** — a `g` flag broke `.test()` in a loop).

**`parseReleaseName(name)`** (order matters): (1) `season` from first `SEASON_EP_RE` else `TEMP_EP_RE` match[1];
(2) `yearMatches = [...raw.matchAll(YEAR_RE)]`; pool = matches after the season marker if any, else all;
`year = parseInt(last in pool)`; (3) `cutIdx` = season marker index, else index of first year at `index > 0`
(leading 4-digit token stays in the title); `titlePart = raw.slice(0, cutIdx)`; (4) `titlePart.replace(PAREN_YEAR_RE,' ')`;
(5) `split(/[._\-\[\](){} ]+/)` → `cleanToken` (`replace(/[._\-\[\](){}]/g,' ').replace(/\s+/g,' ').trim()`), drop empties;
(6) per token: drop if `TAG_RE.test(t)`; keep first token when `/^\d{4}/.test(raw.trim()) && /^\d{4}$/`;
drop when `t.replace(/\d+$/,'').length <= 1`; else keep; (7) pop trailing tokens while
`titleTokens.length > 1 && GROUP_RE.test(last)`; (8) `title = join(' ') || cleanToken(raw).slice(0,60) || 'Unknown'`.

**TMDB canonicalization**: cache key `` `${type}|${parsed.title.toLowerCase()}` ``, TTL `15*60*1000`; `kind = movie?'movie':'tv'`;
`results[0]`, title = `title||name||parsed.title`, year = first 4 digits of `release_date||first_air_date`; prune when
`size > 500` (only entries older than TTL); no key/no results → `null`. Effective `title = meta?.title||parsed.title`,
`year = meta?.year||parsed.year`.

**Rename (series only, `renameForJellyfin`)**
```
newBase = `${parseReleaseName(name).title}.S{SS}E{EE}`   // padStart(2,'0')
newPath = <destFolder>/<newBase><original ext>
```
Candidates: `VIDEO_EXT_RE`, not starting `.`, sorted by size **desc**; if `ownFiles` non-empty filter by lowercased set.
Per file: `fileEp = v.match(EP_RE)` → its groups, else `rec.season`/`rec.episode`, else torrent-name `EP_RE` groups;
`if (!season || !episode) continue` (episode 0 skipped). Target exists → `unlink` new file + delete its sidecars
(duplicate cleanup); else rename then move sidecars. Sidecar match: `SUB_EXT_RE` and
`f.startsWith(srcBase + '.') || f.startsWith(srcBase + '_')`; destination `dstBase + f.slice(srcBase.length)`; if
destination exists → `unlink(src)` else `rename`. All FS errors logged/swallowed. Movies are never renamed;
non-media never renamed.

## 6. Subtitles

Executable (`subtitleCommand`): dev (`VITE_DEV_SERVER_URL`) → `python <app>/electron/subtitles.py` if it exists;
prod → `<resources>/subtitles.exe`, else `python <resources>/subtitles.py`, else `null`
(log `'[Subs] subtitles.py no encontrado, saltando subtítulos'`).
Per video file: spawn `windowsHide:true`, env `{...process.env, PYTHONIOENCODING:'utf-8'}`, kill `SIGTERM` after `60_000` ms:
```
<cmd> <args…> fetch --title "<title>" --type <movie|series> --dest <absolute video path> [--season S --episode E]
```
`--season/--episode` only when `type==='series'` **and** torrent name matched `EP_RE`; raw unpadded groups.
Worker title derivation (verbatim):
```ts
name.replace(/\b(19|20)\d{2}\b/g,' ').replace(EP_RE,' ').replace(/[.\-_]+/g,' ')
  .replace(/\b(1080p|720p|4k|2160p|web[- ]?dl|bluray|webrip|hdr|x264|x265|h\.?265|hevc|h\.?264|aac|ac3|ddp5[.\s]?1|atmos|5[.\s]?1|7[.\s]?1|dual|latino|english|spanish|extended|unrated|repack|proper|nf|amzn|atvp|itunes|hmax|dsnp|uhd|remux|s\d{1,2}|complete|season|series|episode)\b/gi,' ')
  .replace(/\s{2,}/g,' ').trim()
// then pop trailing /^[A-Z0-9]{2,}$/ non-lowercase tokens while length > 3; empty -> raw name
```
`isSeries = type === 'series' || !!EP_RE.exec(name)`. Service (`subtitles.py`, no API key):
`https://opensubtitles-v3.strem.io/subtitles/<movie|series>/<imdbId|imdbId:season:episode>.json` → `subtitles[]`
(`url`,`lang`,`name`, only `http(s)` URLs). IMDb resolution when `--imdb` absent:
`https://v3.sg.media-imdb.com/suggestion/x/<title[ year]>.json` → `d[]` (`id` matching `^tt\d+$`, `q`/`qid`, `y`);
series requires `'series'|'tv'` in `q`, movies reject `'series'`; year must match exactly or ±1.
Language preference: `spa` → API langs `('spl','spa')` (latino first), `en` → `('eng','en')`; first non-empty list wins,
first candidate used. Output `<video base>.<requested lang><ext>` → `.spa.srt`/`.en.srt`
(ext from URL path if in `.srt .vtt .ass .ssa .sub`, else `.srt`); existing file kept. Validation: reject `> 10 MiB`,
empty, or HTML (`<!doctype html|<html|<head|<body` in first 512 bytes lstripped/lowercased); write `<dest>.part` then
`os.replace`. Exit `1` = imdb unresolved, `2` = none found (worker ignores). Sidecars then renamed with the video (§5).

## 7. Persistence (SQLite, exact)

```sql
CREATE TABLE IF NOT EXISTS settings (
  id INTEGER PRIMARY KEY, torbox_token VARCHAR DEFAULT '', realdebrid_token VARCHAR DEFAULT '',
  realdebrid_refresh_token VARCHAR DEFAULT '', realdebrid_client_id VARCHAR DEFAULT '',
  realdebrid_client_secret VARCHAR DEFAULT '', destination_folder VARCHAR DEFAULT '',
  movies_folder VARCHAR DEFAULT '', series_folder VARCHAR DEFAULT '', auto_remove_completed BOOLEAN DEFAULT 0,
  tmdb_api_key VARCHAR DEFAULT '', last_update_prompt VARCHAR DEFAULT ''
);
CREATE TABLE IF NOT EXISTS downloads (
  id INTEGER PRIMARY KEY AUTOINCREMENT, torbox_id VARCHAR UNIQUE, name VARCHAR DEFAULT 'Pending...',
  status VARCHAR DEFAULT 'downloading', progress INTEGER DEFAULT 0, local_status VARCHAR DEFAULT 'pending',
  local_progress INTEGER DEFAULT 0, local_speed INTEGER DEFAULT 0, local_eta VARCHAR DEFAULT '',
  local_path VARCHAR, service VARCHAR DEFAULT 'torbox', type VARCHAR DEFAULT '', season INTEGER,
  episode INTEGER, created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
```
No explicit indexes (only PK + `torbox_id UNIQUE`). Migrations attempted in order, each in try/catch:
`downloads.local_eta`, `downloads.service`, `settings.realdebrid_token`, `settings.realdebrid_refresh_token`,
`settings.realdebrid_client_id`, `settings.realdebrid_client_secret`, `settings.tmdb_api_key`,
`settings.last_update_prompt`, `settings.movies_folder`, `settings.series_folder`, `downloads.type`,
`downloads.season`, `downloads.episode`. Then if `SELECT COUNT(*) FROM settings === 0` → `INSERT INTO settings (id) VALUES (1)`.
Every access hardcodes `WHERE id = 1`. `getSettings` coerces `auto_remove_completed` to `Boolean`;
`updateSettings` builds `UPDATE settings SET <k>=? …` skipping `id` (booleans → `0/1`);
`getDownloads` = `ORDER BY created_at DESC`; `addDownload` = `INSERT OR IGNORE` using the object's own keys;
`updateDownload` = dynamic `UPDATE … WHERE torbox_id = ?` skipping `id`/`torbox_id`; `deleteDownload` by `torbox_id`.

Settings keys & defaults: `torbox_token=''`, `realdebrid_token=''`, `realdebrid_refresh_token=''`,
`realdebrid_client_id=''`, `realdebrid_client_secret=''`, `destination_folder=''`, `movies_folder=''`,
`series_folder=''`, `auto_remove_completed=0`, `tmdb_api_key=''`, `last_update_prompt=''` (no key/value table).
`downloads.status`: `downloading` (default), `pending`, `waiting_files_selection`, `downloaded`, `completed`,
`cached`, `finished`, `magnet_conversion`, `unknown`; set to `downloading` after successful `rd-select-files`.
`downloads.local_status`: `pending`, `queued`, `Downloading i/n...`, `Downloading i/n (intento k)...`,
`Downloading i/n (p%)`, `completed`, `failed: <msg>`. `type ∈ ''|'movie'|'series'`; `service ∈ 'torbox'|'realdebrid'`.

## 8. Session cache

`season-cache.ts`, main process, in-memory, session-only. Key `` `${imdbId}:${season}` `` (raw number, no padding);
value `{ ts: Date.now(), episodes: Record<string, unknown[]> }`; **no expiry**; `MAX_ENTRIES = 100` — on insert when
`size >= 100` evict the entry with the smallest `ts` (one linear scan, first on tie); read returns `null` when missing
or `typeof episodes !== 'object' || episodes === null`; writes overwrite and use `episodes || {}`.
IPC `get-season-cache` → `{found, episodes}` / `{found:false, episodes:{}}`; `save-season-cache` → `{success:true}`.
Related: `tmdbCache` (`Map`, TTL 15 min, prune past 500) and `_catalogManifest` memo.

## 9. IPC surface

| Channel (preload) | Behavior |
|---|---|
| `get-settings` / `set-settings` | Read row (booleans coerced) / dynamic-column update `WHERE id=1` → `{success:true}` |
| `search-metasearch` | Stream metasearch; forwards `search-progress`; returns `{success,data:results}` |
| `get-downloads` | All rows, `created_at DESC` |
| `get-season-cache` / `save-season-cache` | Season cache get `{found,episodes}` / save `{success:true}` |
| `get-downloaded-episodes` | FS + DB scan for SxxEyy → `{episodes:[…], queued:[…]}` |
| `add-magnet` / `add-torrent-url` | Add to TorBox/RD, upsert DB row, emit `downloads-updated` |
| `torbox-has-hash` | Compare lowercased `hash`/`info_hash` over `mylist` → `{has}` |
| `control-torrent` | `controltorrent`; on operation `delete` also delete row |
| `cancel-download` | Abort local, delete row, emit update, fire-and-forget cloud delete |
| `clear-completed` | Cloud-complete **and** `local_status==='completed'` → cloud delete + row delete |
| `auth-start` / `auth-poll` | TorBox device code / token exchange (persists `torbox_token`) |
| `torbox-user-info` | `GET /user/me` (`'No token'` when unset) |
| `rd-auth-start` / `rd-auth-poll` | RD device code / credentials+token (persists 4 keys; `pending` passthrough) |
| `rd-user-info` / `rd-traffic` | `GET /user` / `GET /traffic` (`'No token'`) |
| `rd-select-files` | Select all files, then `status='downloading'` + emit update |
| `test-metasearch` | Search `'ubuntu'` → `{success, detail:'MetaSearch ready — N results …'}` |
| `select-folder` | Native directory picker → path or `null` |
| `get-logs` / `get-app-version` / `open-folder` | Log buffer (≤500) / `app.getVersion()` / `shell.openPath` → `{success,error}` |
| `check-plugins` / `update-plugins` | GitHub version diff / download updated `.py` |
| `tmdb-lists` / `tmdb-detail` / `tmdb-season` / `tmdb-search` | Spawn `tmdb-provider.py` `lists`/`detail`/`season`/`search`, 30 s |
| `tmdb-validate` | `GET /configuration`; persists key on `images`; 10 s timeout |
| `latino-search` / `latino-search-batch` | Spawn `latino-providers.py --stream …` (45 s, forwards progress) / without `--stream` |
| `search-batch` | Batch metasearch → `{success,data}` |
| `catalog-manifest` / `catalog-items` / `catalog-meta` | Stremio catalog addon `manifest.json` / `catalog/<type>/<id>.json` / `meta/<type>/<imdb>.json` |
| `comet-manifest` / `comet-streams` | Comet `manifest.json` / `stream/<type>/<id>.json`; validates `type∈movie|series`, `imdbId` `/^tt\d{5,10}$/`, series needs int season/episode ≥1 |
| `check-for-updates` / `download-update` / `install-update` / `dismiss-update` | Manual check (bypasses cooldown) / download / `quitAndInstall(false,true)` / write `last_update_prompt` |
| `flaresolverr-restart` / `flaresolverr-status` | Kill+restart (emits `flaresolverr-ready`) / `{status:'ready'|'starting'|'failed'|'off'}` |

Main→renderer events: `downloads-updated`, `app-log`, `search-progress` `{tabId,…}`, `search-error` `{tabId,error}`,
`latino-search-progress`, `flaresolverr-ready`, `update-available`(version), `update-not-available`,
`update-download-progress`(percent), `update-downloaded`, `update-error`(message).
`useApi.ts` maps pseudo-REST paths (`/settings`, `/downloads/add`, `/downloads/cancel/:id`, `/auth/poll/:code`,
`/rd/select-files`, …) onto these channels; unknown paths resolve `{success:true}`.

## 10. Failure modes (exact strings)

| Trigger | String / branch |
|---|---|
| Missing token | `'TorBox token is not configured'`, `'Real-Debrid token is not configured'` |
| Add returned no id | `'No se pudo obtener el id del torrent'` |
| TorBox hash present, differing files | body `DIFF_ISSUE` → confirm `torbox-has-hash`, else `error||detail||'DIFF_ISSUE'` |
| Batch candidate unusable | `'Sin enlace ni info_hash'`; generic add failure UI `'Error desconocido del servicio'` |
| Destination unset | `'Destination folder is not configured'` / `'No destination folder configured (set movies/series folders in Settings)'` |
| TorBox no files | `'TorBox returned no downloadable files'` |
| Link failures | `TorBox did not return a download link for <file>: <reason>`, `No download URL returned for link i/n`, `'All N link(s) failed to unrestrict or download'` |
| RD info/links | `'Failed to get torrent info from Real-Debrid'`, `'Real-Debrid returned no download links for this torrent'` |
| CDN allowlist | `Security: Download URL <url> is not from a recognized debrid CDN.` (+ constructor variant in §3) |
| Stream/verify | `Truncated download: got X of Y bytes`, `'Range not supported by CDN'`(+`rangeIgnored`), `'Cancelled'`, `Failed to verify <file>: expected X bytes, got Y`, `Download failed for <file>: no data received (X bytes expected)`, `Failed to download <file>: <error>`, `Failed to download part i: <error>` |
| Generic crash | `local_status = 'failed: '+err.message` |
| HTTP | TorBox `{'Timeout','The request to TorBox timed out.'}`; RD `{'Timeout','Request to Real-Debrid timed out.'}`; RD `{'AuthError','Real-Debrid token is invalid or expired.'}` |
| RD auth | `{success:false,pending:true,error:'Authorization pending'}`, `'Invalid credentials response'`, `'No access token in response'`, `'Failed to get token'`; TorBox user-info `'No token'` |
| TMDB | `'TMDB API key not configured'`, `'Invalid API key'` (status_code 7), `'Validation failed'`, `'Validation timed out'`, `Failed to parse TMDB response: <preview>` |
| metasearch | `'Search timed out'` (stream), `'Search failed'`; spawn/JSON failure → `[]` |
| plugins/catalog | `'Failed to fetch plugin list from GitHub'`, `<name>: not found in repository`, `'Failed to fetch catalog manifest'`, `'Failed to fetch catalog items'`, `'Failed to fetch meta'`, `'Failed to fetch Comet manifest'`, `'Failed to fetch Comet streams'`, `'Invalid type (expected movie|series)'`, `'Invalid IMDb id'`, `'Series streams require season and episode'` |
| Best-effort only (logged) | `RD delete for <id> failed:`, `TorBox delete for <id> failed:`; updater ≥3 failures → 6 h cooldown, dismissed prompt → 24 h |

## 11. UNKNOWN / gaps material for a faithful port

1. TorBox device-code schema beyond `code`/`device_code` never read; polling is a hardcoded 5 s loop with **no timeout or attempt cap**.
2. TorBox `success:false` HTTP-200 semantics for `/torrents/requestdl` only inferred from the retry loop.
3. Full `download_state` / RD `status` enumerations unknown; only values in §7 are compared.
4. RD refresh implemented but never invoked → post-`AuthError` recovery is `UNKNOWN`.
5. Windows reserved names and path-length limits are not handled at all.
6. Resume needs `expectedSize > 0`; when debrid omits size the engine always restarts from byte 0.
7. Axios `timeout` semantics on a streaming response (mid-stream abort) are `UNKNOWN`.
8. No monotonic guard on `local_progress`; no persisted queue — restart relies on the §4 startup re-arm.
