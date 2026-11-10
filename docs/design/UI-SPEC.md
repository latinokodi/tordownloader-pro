# TorDownloader PRO — UI Specification (egui 0.35 / Windows / Spanish)

Units are egui points = px at 100 % Windows scaling. Every colour/size below is a `const` in one `tokens.rs`; no literal may appear in a view fn. Hex `H` → `Color32::from_rgb(0xR,0xG,0xB)`.
**Direction — "refined industrial":** declassified-telemetry typography (Segoe UI + Consolas numerals) on a warm near-black substrate, ONE amber accent, 1 px hairline rules instead of shadows. Brand anchor survives (amber on near-black, flat surfaces, zero gradients) but density, alignment and states become enterprise-grade.

## 1. Design tokens

### 1.1 Colour — 1 accent, used only for meaning (never decoration, never status success/error)

| Token | Hex | Usage | Contrast vs. its background |
|---|---|---|---|
| `BG_CANVAS` | `#0A0A0C` | App background behind sidebar + content | — (base; 17.68:1 with `TEXT_PRIMARY`) |
| `BG_SURFACE` | `#141419` | Cards, tables, inputs' well, sidebar | 1.08:1 vs canvas — **tone only**: a surface must always also carry `BORDER_SUBTLE` |
| `BG_ELEVATED` | `#1D1D24` | Toasts, dropdowns, popovers, active row, segmented container | 1.18:1 vs canvas — pair with border + top highlight |
| `BG_HOVER` | `#26262F` | Hover fill for rows, ghost buttons, nav items | 1.22:1 vs surface; `TEXT_PRIMARY` on it = 13.40:1 |
| `BORDER_SUBTLE` | `#2A2A33` | All 1 px dividers, card outlines, input resting outline | 1.29:1 — decorative, WCAG-exempt; never the sole affordance |
| `BORDER_STRONG` | `#6A6A78` | Control outlines that identify a control (input, segmented, outline button), selected-card edge | 3.45:1 surface / 3.15:1 elevated → **passes AA 3:1 UI** |
| `TEXT_PRIMARY` | `#F2F2F3` | Titles, values, table title column | 16.41:1 surface, 17.68:1 canvas → **AAA** |
| `TEXT_SECONDARY` | `#A6A6B0` | Labels, subtitles, secondary column text, pill text | 7.61:1 → **AAA** |
| `TEXT_MUTED` | `#82828E` | Captions, helper text, timestamps, units | 4.84:1 surface → **AA 4.5 pass** (11 px floor; never smaller) |
| `TEXT_INVERSE` | `#0A0A0C` | Text on accent / on danger fill | 12.14:1 on accent → **AAA** |
| `ACCENT` | `#FFC107` | Brand: primary button, progress fill, focus ring, active nav, download state | 11.26:1 surface → **AAA** |
| `ACCENT_HOVER` | `#FFD24A` | Primary button hover, nav icon hover | 12.74:1 → **AAA** |
| `ACCENT_PRESS` | `#E3A900` | Primary button pressed | 8.69:1 → **AAA** |
| `TEXT_ON_ACCENT` | `#0A0A0C` | Label inside primary button / segmented active | 12.14:1 on accent → **AAA** |
| `SUCCESS` | `#3DD68C` | `Completada`, success banner, done dot | 7.55:1 on its tint, 9.96:1 surface → **AA large + normal** |
| `WARNING` | `#FF9F45` | `Reintentando`, degraded config, orphan files | 7.05:1 on its tint → **AA** |
| `DANGER` | `#FF5C63` | `Fallida`, destructive action, validation | 5.11:1 on its tint, 6.20:1 surface → **AA** |
| `INFO` | `#6BA6FF` | `Esperando al debrid`, neutral notices, links | 5.99:1 on its tint → **AA** |
| `PROGRESS_FILL` | `#FFC107` | Progress bar fill (alias of `ACCENT`) | 9.20:1 vs `PROGRESS_TRACK` |
| `PROGRESS_TRACK` | `#26262F` | Progress bar rail | 1.22:1 vs surface (rail is not a text carrier) |
| `FOCUS_RING` | `#FFC107` | 2 px keyboard focus ring, drawn outside the widget | 11.26:1 surface → **passes 3:1** |
| `SCRIM` | `#0A0A0C` @ 60 % | Modal backdrop (`from_rgba_unmultiplied(10,10,12,153)`) | modal fill then sits on `BG_ELEVATED` |

Rule: status colour ≠ brand colour. `ACCENT` never marks "ok" or "error"; a downloading row uses accent because it is *the* active brand action, and it also carries a text label + percentage (never colour alone).

### 1.2 Type scale — Segoe UI only (no web fonts). Load from `C:\Windows\Fonts`: `segoeui.ttf` (Regular), `seguisb.ttf` (Semibold), `segoeuib.ttf` (Bold), `consola.ttf` (Consolas). Register as `FontFamily::Name` "ui" / "ui-sb" / "num"; every size is an `f32` constant, and if `seguisb.ttf` is missing fall back to `segoeuib.ttf` at the same sizes (never synthesise weight).

| Role | px | Weight / face | Line box | Used for |
|---|---|---|---|---|
| Stat value | 28.0 | Semibold "ui-sb" | 32 | Summary tile numbers, transfer counts, total GB |
| Page title | 20.0 | Semibold "ui-sb" | 26 | `Transferencias`, `Buscar`, `Ajustes`, `Registro` |
| Section title | 15.0 | Semibold "ui-sb" | 20 | `Biblioteca`, `Debrid`, `Metadatos y búsqueda` |
| Card title | 14.0 | Semibold "ui-sb" | 18 | Transfer name, result title (truncated to 1 line) |
| Body | 13.0 | Regular "ui" | 18 | Buttons, input text, table cells, paragraph copy |
| Secondary | 12.0 | Regular "ui" | 16 | Field labels, subtitles, pill text, table meta |
| Caption | 11.0 | Regular "ui" | 14 | Helper text, timestamps, units, column headers |
| Numeric / mono | 12.0 | Regular "num" (Consolas) | 16 | Size, seeds, %, speed, ETA, log timestamps — always right-aligned |

Line box is not a CSS property: set `ui.spacing_mut().interact_size.y` = the line box for rows, and for stacked text add `ui.add_space(line_box - size)`; never fake leading with empty labels.

### 1.3 Spacing, radii, borders

4-base scale, px: **4, 8, 12, 16, 20, 24, 32, 40** (+`2` hairline gap only). Page section gap **24**; card inner padding **16** (dense tables) / **20** (forms); gap between cards **16**; label→input **6**; input→input **12**; icon→label **8**; button pair gap **8**; table cell padding **10 × 8**.
Radii (egui `CornerRadius`, u8): chip/tag **4**, control/input/button/pill/segmented **6**, card **8**, panel/toast/modal **10**, progress bar & status dot **H/2**. No larger radii; no 0 (0 reads as the old crude build).
Borders: hairline **1.0** everywhere, emphasis **1.0** `BORDER_STRONG`, focus ring **2.0** drawn at `rect.expand(2.0)`.

### 1.4 Depth without shadows (egui has no `box-shadow`)

Three rules only: **(a)** elevation = one tone step up (`SURFACE`→`ELEVATED`) **plus** `Stroke::new(1.0, BORDER_SUBTLE)`; **(b)** every raised panel gets a 1 px inner top highlight `from_rgba_unmultiplied(255,255,255,14)` painted on its top edge, and every recessed input gets a 1 px inner top shade `from_rgba_unmultiplied(0,0,0,60)`; **(c)** never stack surface-on-surface more than 2 levels — the third level is a divider, not a new card.

### 1.5 Motion — short, mechanical, no bounce

| Transition | Duration (s) | Easing |
|---|---|---|
| Hover in / out (fill, text) | 0.10 / 0.14 | `ctx.animate_bool_with_time(id, v, t)` |
| Press feedback | 0.06 | same; also offset content +1 px y |
| Focus ring appear | 0.08 | same |
| Tab / panel switch, toast in | 0.18 | manual lerp `t·(2−t)` then `1−(1−t)³` — *ease-out-cubic* |
| Toast out | 0.12 | linear fade + 8 px rise |
| Progress value | 0.25 | `animate_value_with_time(id, ratio, 0.25)` — never >0.35 |
| Indeterminate shimmer | 1.20 loop | only while `busy`, only inside the bar rect |

Never animate `rect`/`min_size`/layout (causes row reflow); animate colour, alpha, and x/y offsets painted inside a fixed rect. Under `prefers-reduced-motion` equivalent (`CFG_REDUCED_MOTION`): all durations → 0.0 except progress 0.25.

## 2. Layout

| Region | Size (px) | Contents |
|---|---|---|
| Sidebar | **232** wide, full height | Brand block (56 h) → nav list (4 items, 34 h each, 8 gap) → flexible spacer → footer status pill + version (11 `TEXT_MUTED`) |
| Header | **56** high | Page title (20) + subtitle (12) left; 0–2 action buttons right, baseline-aligned to title; 1 px `BORDER_SUBTLE` bottom edge |
| Status bar | **32** high | Left: connection/provider state (dot + 12 px text). Right: `N en la lista · M activas`, then version |
| Content | padding **24 l/r**, **20 t**, **24 b**; max-width **1160** centred | Page = summary row → 24 gap → primary block (table/list/form) |
| Grid | column gap **16**, row gap **12** | Stat tiles: 4 across, equal fr, 1 px separators rather than 4 cards |
| Table | row **40**, header **32**, divider 1 px bottom | See 3.10 |

**Responsive (window 940×600 min, 1180×760 default).** Compression order: (1) table drops `Indexer` column below **1040** total width and `Seeds` below **980**; (2) stat row 4 → 2 tiles below **1024** (2×2, gap 12); (3) sidebar collapses **232 → 64** icon rail below **1024** (labels become hover tooltips, 16 px icon centred); (4) header subtitle hides below **1000**. **Never wrap or ellipsize:** status pill, percentage, byte counts, button rows, numeric columns (fixed widths 88 / 64 / 40 px, right-aligned) — they are fixed-width and reserve space; only the title column flexes and truncates with a single-line galley + `…`.

## 3. Component specs

**3.1 Sidebar.** `BG_SURFACE`, right border 1 `BORDER_SUBTLE`. Brand block: 8 px square accent bar (3 wide × 18 h) + "TorDownloader" 14 Semibold + "PRO" 11 `TEXT_MUTED` in a 4-radius chip (`BORDER_SUBTLE` outline, 2 × 5 padding). Nav item: h **34**, radius 6, padding x **10**, icon 16 `TEXT_MUTED` + gap 10 + label 13. Normal: fill transparent, `TEXT_SECONDARY`. Hover: fill `BG_HOVER` (0.10 s), label `TEXT_PRIMARY`. Active: fill `#352C16` (accent @14 %), left 3 px `ACCENT` bar full height, label `TEXT_PRIMARY` Semibold, icon `ACCENT`; no shadow. Footer pill: h **26**, radius 6, fill `BG_ELEVATED`, stroke 1 `BORDER_SUBTLE`, 6 px dot + gap 8 + 11 px text (`Conectado · TorBox` / `Sin token` in `WARNING`).

**3.2 Page header.** h 56; title 20/26 `TEXT_PRIMARY`; subtitle 12/16 `TEXT_MUTED`, gap **2** under title (2-line block 44 high, vertically centred). Actions: h 34 (md), gap 8, right-aligned, `ui.with_layout(Layout::right_to_left(Align::Center))`; primary action always rightmost. Never more than 2 visible actions; the rest go to an overflow icon button 32 × 32.

**3.3 Card / surface panel.** Fill `BG_SURFACE`, radius 8, stroke 1 `BORDER_SUBTLE`, inner padding 16 (20 for forms), top 1 px highlight per 1.4. Header strip inside card: title 14 Semibold, 12 px to content, optional right-aligned meta (11 `TEXT_MUTED`), then 1 px divider with 8 px breathing on both sides. No nested cards; sub-sections use 1 px dividers indented 0.

**3.4 Stat tile.** h **76**, padding 16, radius 8, fill `BG_SURFACE`, 1 px `BORDER_SUBTLE`. Layout: label 11 `TEXT_MUTED` top; value 28/32 Semibold `TEXT_PRIMARY`, 4 px under label; delta 11 on the value's baseline right, `SUCCESS`/`DANGER` with `↑`/`↓` glyph, gap 4. Tiles in a row share **1 px vertical separators** and are flush (no gap) to read as one instrument panel; the row itself is one card. Empty value renders `0`, never `—` alone; zero-state delta hidden.

**3.5 Status pill.** h **22**, radius 6, padding x 8, gap 6 with a **6 px dot**; text 12 Regular. Dot = filled circle; `En cola` and `Cancelada` use a **hollow** 1 px dot so status is never colour-only. Backgrounds are 14 % tints over `BG_SURFACE`; contrasts measured text-on-tint.

| Estado (label) | Text | Tint bg | Ratio |
|---|---|---|---|
| `En cola` | `TEXT_SECONDARY` | `#232329` | 6.48:1 |
| `Esperando al debrid` | `INFO` `#6BA6FF` | `#202839` | 5.99:1 |
| `Descargando 42 %` | `ACCENT` `#FFC107` | `#352C16` | 8.46:1 |
| `Completada` | `SUCCESS` `#3DD68C` | `#1A2F29` | 7.55:1 |
| `Fallida` | `DANGER` `#FF5C63` | `#351E23` | 5.11:1 |
| `Cancelada` | `TEXT_SECONDARY` | `#232329` | 6.48:1 |

**3.6 Buttons.** Radius 6, text 13 (md) / 12 (sm), padding x **14** (md) / **10** (sm), h **34** / **28**; gap between icon and label 8, icon 16 (md) / 14 (sm).
*Primary:* fill `ACCENT`, label `TEXT_ON_ACCENT` Semibold; hover `ACCENT_HOVER` (0.10 s); pressed `ACCENT_PRESS` + content offset y+1; disabled fill `#2A2A33`, label `TEXT_MUTED` at 0.55 alpha, no hover.
*Secondary:* fill transparent, stroke 1 `BORDER_STRONG`, label `TEXT_PRIMARY`; hover fill `BG_HOVER` + stroke `#7C7C8A`; pressed fill `#2A2A33`.
*Ghost:* no fill/stroke, label `TEXT_SECONDARY`; hover fill `BG_HOVER` + label `TEXT_PRIMARY`. Default choice for table row actions.
*Danger:* ghost with `DANGER` label by default; the confirm button is filled `DANGER` with `TEXT_ON_ACCENT` (6.20:1), plus one secondary `Cancelar` to its left.
*Icon-only:* **32 × 32** md / **28 × 28** sm, radius 6, icon 16 centred, ghost states; requires a hover tooltip (12 px) with the action name; `Añadir`/`Quitar` never icon-only.
Focus-visible (all): 2 px `FOCUS_RING` at `rect.expand(2.0)`, radius 8, only when navigation came from the keyboard.

**3.7 Text input & password.** h **34** (md) / 30 (sm), radius 6, padding x **10**, fill `#0A0A0C` (recessed inside a card), stroke 1 `BORDER_SUBTLE` + inner top shade; text 13 `TEXT_PRIMARY`; placeholder 13 `TEXT_MUTED`. Hover: stroke `#4A4A55`. Focus: stroke 1 `ACCENT` **and** the 2 px ring. Error: stroke `DANGER` + 11 px message under, 4 px gap, `DANGER`. Password: masked with `•` in Consolas, + a 28 × 28 reveal icon button inside the right padding (8 from edge). Labelled field row: label 12 `TEXT_SECONDARY` above (gap 6), optional helper 11 `TEXT_MUTED` below (gap 4) replaced in place by the error; whole row is one `ui` block so labels align at a fixed **180 px** label column in Ajustes, inputs then start at x = 180 + 12.

**3.8 Segmented control** (Serie/Película, TorBox/Real-Debrid). Container h **32**, radius 6, fill `#0A0A0C`, stroke 1 `BORDER_SUBTLE`, padding **2**; segments equal width (min 88 for text, 96 when it must fit `Real-Debrid`), h 28, radius 4, text 12. Inactive: transparent, `TEXT_SECONDARY`, hover fill `BG_ELEVATED`. Active: fill `#352C16`, stroke 1 `ACCENT`, text `ACCENT` Semibold. No slider animation; 0.10 s fill cross-fade only.

**3.9 Progress bar.** Track h **6**, radius 3, fill `PROGRESS_TRACK`; fill `PROGRESS_FILL`, radius 3, minimum drawn width **6 px** so 1 % is visible, width = `ratio·track_w` animated 0.25 s. Row layout: bar (max width **240**, min 120, `ui.available_width().min(240.0)`) → gap 8 → `42 %` 12 mono `TEXT_SECONDARY`, fixed 40 right-aligned → gap 12 → `1,2 GB / 8,4 GB` 11 mono `TEXT_MUTED` → gap 12 → `24,6 MB/s` 11 mono `TEXT_SECONDARY`, fixed 76 right-aligned (shows `—` when unknown, ETA in the same slot when speed is 0). Indeterminate (no `bytes_total`): 30 %-wide accent block sliding 1.2 s; label stays `Conectando con el debrid`.

**3.10 Search results table.** Header 32, fill `BG_SURFACE`, labels 11 `TEXT_MUTED` sentence case; row **40**, 1 px `BORDER_SUBTLE` bottom divider, no side borders. Columns: `Título` flex (truncate, 14 → 13 px on narrow), `Tamaño` **88** right mono, `Seeds` **64** right mono, `Indexer` **120** left 12 `TEXT_MUTED`, `Acción` **96** right. Zebra: even rows `#17171B` on card `BG_SURFACE`; hover row `BG_HOVER` (0.10 s); selected row `#2A2A33` + 2 px `ACCENT` left bar. Row action = ghost button `Añadir` 28 h, always present (no hover reveal — it would jump layout). Seeds ≤ 3 render `DANGER`. Header is sticky (`ScrollArea` + fixed header painted outside the scroll).

**3.11 Empty state.** Centred in the content area, block max-width **320**, top offset **72** from content top. Icon **32** (`TEXT_MUTED`, 1.5 stroke), gap 16, title 15 Semibold `TEXT_PRIMARY`, gap 6, body 12 `TEXT_MUTED` max 2 lines centred, gap 20, one md primary button. No illustration, no emoji.

**3.12 Toast & inline banner.** *Toast:* fixed `Area` at right-bottom, margin **24**, width **360**, min-h **44**, radius 10, fill `BG_ELEVATED`, stroke 1 `BORDER_SUBTLE`, top highlight, left 3 px full-height bar (`SUCCESS`/`DANGER`), icon 16, text 12 `TEXT_PRIMARY` 2 lines max, close icon 24 × 24 ghost; enter 0.18 s ease-out (slide 8 px up), auto-dismiss **5 s** success / **never** error; stack upward, gap 8, max 3 then oldest collapses into `+2`. *Inline banner:* full content width, h auto (min 44), radius 8, padding 12 × 14, fill = status tint, stroke 1 = status colour at 35 % alpha, icon 16 + text 12 `TEXT_PRIMARY` + right-aligned action button (ghost, 28 h). Error banners persist until the error is resolved or dismissed; success banners never need an X.

## 4. Interaction & states

| State | Rendering (mandatory for every async action) |
|---|---|
| Idle | Button enabled, label imperative verb, no indicator |
| Loading | Button disabled + label keeps its verb + leading `Spinner` 14 px (never replaces the label with "Cargando…"); skeleton rows (h 40, `BG_HOVER`, 0 radius, 0.9 opacity) while the first page loads; >1.5 s adds a 12 px `TEXT_MUTED` line `Sincronizando con el debrid…` |
| Empty | 3.11, distinguishing *first use* (`Aún no hay transferencias`) from *filtered* (`Ningún resultado coincide con «x»` + `Limpiar filtros` ghost button) |
| Error | Inline banner 3.12 with what happened + next step + `Reintentar`; the user's input is preserved; no raw codes, no stack traces |
| Success | Toast + the item appearing in the list; `Guardar ajustes` shows a `Guardado` state on the button for 1.5 s |
| Partial | Per-row status pills carry their own state; one failing row never blanks the table |
| Disabled | `add_enabled(false)` + 0.55 alpha, no hover, tooltip explaining why (e.g. `Añade el token de TorBox en Ajustes`) |

**Focus-visible:** ring only when the last input was a key event (`ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Key{..})))`). Mouse clicks never show the ring. Tab order = visual order; `Enter` submits the focused form, `Esc` closes overlays; the ring is never clipped (expand 2 px inside padding).
**Disabled rule:** a control is disabled only when the action is impossible, never because it is merely risky; if disabled, a tooltip states the unlock condition.
**No double-submit — two rules:** (1) every async action owns one `busy: bool` in state and its handler starts with `if self.busy { return; }` *before* `spawn`, so a repaint between click and message cannot fire twice; (2) buttons render disabled while `busy`, and `busy` clears only in the `poll_messages` arm for that action's own reply — never on click, never on a timer. Row actions additionally key the busy flag by `transfer.id`, so one row's spinner never blocks another.

## 5. Microcopy (Spanish, sentence case, imperative verbs, specific numbers)

Rules: sentence case everywhere (no Title Case, no ALL CAPS); buttons = imperative verb + object (`Añadir`, `Guardar ajustes`, `Reintentar`); numbers always specific and formatted with Spanish comma decimals and `·` as separator; error = **what happened + next step** in one or two sentences, never a code; in-progress uses `…` (`Sincronizando…`), never `...`; quoted titles use `«»`; no exclamation marks; no second-person plural.

1. Status labels: `En cola` · `Esperando al debrid` · `Descargando 42 %` · `Completada` · `Fallida` · `Cancelada`.
2. Empty transfers (first use): title `Aún no hay transferencias`; body `Busca un título, elige un resultado y pulsa «Añadir».`; action `Ir a Buscar`.
3. Empty search: `Sin resultados para «la casa del dragón»`; body `Prueba con menos palabras o revisa la URL de Jackett en Ajustes.`; action `Revisar Ajustes`.
4. Token missing (blocking): `Falta el token de TorBox. Añádelo en Ajustes › Debrid y vuelve a intentarlo.`
5. Save failure: `No se pudieron guardar los ajustes: el Administrador de credenciales rechazó el token. Verifica el token en Ajustes › Debrid.`
6. Add failure: `No se pudo añadir «La casa del dragón T03E02»: el debrid no aceptó el enlace magnet. Revisa el token y reintenta.`
7. Success: `Añadido: La casa del dragón T03E02 (TorBox) · 1,4 GB`.
8. Result count + refresh: `12 resultados · Jackett respondió en 840 ms` and `Sincronizado: 3 cambios en 2 s`.

## 6. Anti-patterns to avoid

- **No pure `#000000` and no neon** (`#4AF626`-style success is banned): near-black + desaturated semantic colours only.
- **No glows, gradients, blurs or fake shadows**: depth is tone + 1 px border + top highlight (1.4). Glows on amber instantly read as amateur.
- **No card-in-card-in-card**: max 2 surface levels; the third is a divider.
- **No rainbow status**: status = tint + dot + text label; never a coloured row background, never colour without a word.
- **No equal-weight everything**: exactly one primary (amber) action per screen; everything else is secondary/ghost — two amber buttons on one page is a bug.
- **No title-case, uppercase micro-labels or emoji** anywhere; no `!`; no "Por favor".
- **No spinner replacing button text**, no full-screen blocking spinner, no unlabelled progress: percentage + bytes + speed always present.
- **No layout shift on state change**: reserved fixed widths for pills, numbers and button rows; skeletons match final row height exactly (40).
- **No hover-only affordances** (hover-revealed row actions, hidden labels): they break keyboard and cause jumps; keep controls present and dim state instead.
- **No fake data in production paths**: never invent speeds/ETAs/sizes; unknown renders `—` (Consolas), and 0 is `0`, not an invented average.
