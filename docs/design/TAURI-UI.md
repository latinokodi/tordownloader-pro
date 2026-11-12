# TorDownloader PRO — Tauri 2 UI Specification (WebView2 · HTML + CSS custom properties + vanilla ES modules · Spanish)
Extends the retired egui-era design spec (archived in git history). Palette, type scale, spacing, radii, borders, copy and state rules are inherited **unchanged**; §2 lists only what CSS adds — each addition has an exact value and a scope it may not leave. UI-SPEC wins every conflict. No React, no Tailwind, no npm, no build step: one `index.html`, `styles/tokens.css`, `styles/app.css`, ES modules.

## 1. CSS architecture — 2 files, 5 cascade layers
```html
<meta name="color-scheme" content="dark"> <!-- native controls/scrollbars dark, no white flash -->
<link rel="stylesheet" href="styles/tokens.css"><link rel="stylesheet" href="styles/app.css">
```
`tokens.css` is the only file allowed to contain a colour literal; its first line fixes cascade order so `app.css` can never win a token fight. UI-SPEC name → alias: `BG_CANVAS→--bg`, `BG_SURFACE→--surface`, `BG_ELEVATED→--elevated`, `BORDER_SUBTLE→--line`, `BORDER_STRONG→--line-strong`, `TEXT_PRIMARY→--text`, `ACCENT→--accent`, `FOCUS_RING→--ring`.
```css
@layer tokens, reset, base, components, utilities;
:root{
  color-scheme:dark;
  --bg:#0A0A0C; --surface:#141419; --elevated:#1D1D24; --hover:#26262F;
  --line:#2A2A33; --line-hover:#4A4A55; --line-strong:#6A6A78; --line-strong-hover:#7C7C8A;
  --text:#F2F2F3; --text-2:#A6A6B0; --text-3:#82828E; --on-accent:#0A0A0C;
  --accent:#FFC107; --accent-hover:#FFD24A; --accent-press:#E3A900;
  --ok:#3DD68C; --warn:#FF9F45; --danger:#FF5C63; --info:#6BA6FF;
  --track:#26262F; --fill:#FFC107; --ring:#FFC107; --scrim:rgba(10,10,12,.6);
  --tint-neutral:#232329; --tint-info:#202839; --tint-accent:#352C16; --tint-ok:#1A2F29; --tint-danger:#351E23;
  --zebra:#17171B; --selected:#2A2A33; --disabled:#2A2A33; --scroll-thumb:#3A3A45; /* new — §2.9 only */
  --font-ui:"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif; /* no @font-face → no FOUT/FOIT */
  --font-num:"Cascadia Mono",Consolas,ui-monospace,monospace;
  --fs-stat:28px;--lh-stat:1.143; --fs-title:20px;--lh-title:1.3; --fs-section:15px;--lh-section:1.333;
  --fs-card:14px;--lh-card:1.286; --fs-body:13px;--lh-body:1.385; --fs-2nd:12px;--lh-2nd:1.333;
  --fs-cap:11px;--lh-cap:1.273; --fs-num:12px;--lh-num:1.333; /* lh = UI-SPEC line box ÷ px */
  --sp-1:4px;--sp-2:8px;--sp-3:12px;--sp-4:16px;--sp-5:20px;--sp-6:24px;--sp-7:32px;--sp-8:40px;
  --r-chip:4px;--r-ctl:6px;--r-card:8px;--r-panel:10px;--r-full:999px;
  --dur-hover:120ms;--dur-press:80ms;--dur-focus:80ms;--dur-tab:180ms;--dur-toast-out:120ms;
  --dur-progress:250ms;--dur-shimmer:1200ms;
  --ease-out:cubic-bezier(.33,1,.68,1); --ease-in:cubic-bezier(.32,0,.67,0);
  --shadow-1:inset 0 1px 0 rgba(255,255,255,.055),0 2px 4px rgba(0,0,0,.28),0 8px 24px -8px rgba(0,0,0,.55);
  --shadow-2:inset 0 1px 0 rgba(255,255,255,.06),0 2px 8px rgba(0,0,0,.35),0 12px 32px -8px rgba(0,0,0,.65);
  --inset-shade:inset 0 1px 0 rgba(0,0,0,.24);
  --sheen:linear-gradient(90deg,transparent,var(--accent) 35% 65%,transparent); /* §2.3 only */
}
.t-stat,.t-title,.t-section,.t-card{font-weight:600}
.t-stat{font-size:var(--fs-stat);line-height:var(--lh-stat);letter-spacing:-.01em}
.t-title{font-size:var(--fs-title);line-height:var(--lh-title)} .t-section{font-size:var(--fs-section);line-height:var(--lh-section)}
.t-card{font-size:var(--fs-card);line-height:var(--lh-card)} .t-body{font-size:var(--fs-body);line-height:var(--lh-body)}
.t-2nd{font-size:var(--fs-2nd);line-height:var(--lh-2nd);color:var(--text-2)} .t-cap{font-size:var(--fs-cap);line-height:var(--lh-cap);color:var(--text-3)}
.t-num{font-family:var(--font-num);font-size:var(--fs-num);line-height:var(--lh-num);font-variant-numeric:tabular-nums;text-align:right}
```
`app.css` = `@layer reset{…} @layer base{…} @layer components{…}`. Every colour is `var(--…)` (grep gate: `#[0-9A-Fa-f]{6}` must match tokens.css only); geometry literals belong here. UI-SPEC 1.4 hairlines and top highlight stay everywhere — §2.1 names the only two places that gain a shadow.
```css
@layer reset{
  *,*::before,*::after{box-sizing:border-box} *{margin:0} html,body{height:100%}
  body{background:var(--bg);color:var(--text);font-family:var(--font-ui);font-size:var(--fs-body);line-height:var(--lh-body);overflow:hidden; /* the grid scrolls, not the page */
    -webkit-font-smoothing:antialiased;-moz-osx-font-smoothing:grayscale}
  button,input,select,textarea{font:inherit;color:inherit} button{background:none;border:0;padding:0;cursor:pointer;user-select:none} /* chrome only, never body text */
  img,svg{display:block} ::selection{background:var(--accent);color:var(--on-accent)}
}
@layer base{
  main,[data-scroll]{scrollbar-gutter:stable;overscroll-behavior:contain} *{scrollbar-width:thin;scrollbar-color:var(--scroll-thumb) transparent}
  ::-webkit-scrollbar{width:10px;height:10px} ::-webkit-scrollbar-track{background:transparent}
  ::-webkit-scrollbar-thumb{background:var(--scroll-thumb);border:2px solid transparent;border-radius:var(--r-full);background-clip:content-box}
  ::-webkit-scrollbar-thumb:hover{background:var(--line-hover);background-clip:content-box}
  :focus{outline:none} :focus-visible{outline:2px solid var(--ring);outline-offset:2px;border-radius:inherit} /* = UI-SPEC expand(2) */
  @media (forced-colors:active){:focus-visible{outline:2px solid CanvasText}}
  @media (prefers-reduced-motion:reduce){ /* follows Windows "Animation effects" */
    :root{--dur-hover:0ms;--dur-press:0ms;--dur-focus:0ms;--dur-tab:0ms;--dur-toast-out:0ms}
    *,*::before,*::after{animation-duration:1ms!important;animation-iteration-count:1!important}
    .bar__fill{transition-duration:var(--dur-progress)!important} .skeleton{animation:none;opacity:.7} .bar--indeterminate .bar__fill{animation:none;transform:none;width:30%}
  }
}
```
## 2. What CSS unlocks over the former egui UI — exact syntax, exact scope
1. **Layered elevation.** `box-shadow:var(--shadow-1)` for toast / dropdown / popover / tooltip, `var(--shadow-2)` for a modal only. Cards, tiles and rows keep UI-SPEC 1.4 (tone + 1 px border + top highlight) and **never** take a shadow.
2. **1 px inner highlight / recessed well.** Raised panel: `inset 0 1px 0 rgba(255,255,255,.055)` (already inside `--shadow-1`) or standalone; recessed input: `box-shadow:var(--inset-shade)` (UI-SPEC's `rgba(0,0,0,60)` top shade).
3. **Gradients — exactly one is permitted:** `--sheen`, only on `.bar--indeterminate .bar__fill`. No gradient text, page background, button or border anywhere else (UI-SPEC §6).
4. **Transitions.** Only `background-color,color,border-color,opacity,transform,outline-color`; never `box-shadow` on rows, never `width/height/top/left` except `.bar__fill` width. Durations in §4.
5. **`prefers-reduced-motion`** block above: kills hover/press/tab/toast and the sweep, keeps the 250 ms progress. No JS listener.
6. **Sticky table header.** `.tbl th{position:sticky;top:0;background:var(--surface);box-shadow:0 1px 0 var(--line)}` — a collapsed `border-bottom` scrolls away and the background must be opaque or rows show through.
7. **`backdrop-filter` — not allowed in v1** (UI-SPEC §6 bans blurs). If ever approved, toast only and guarded: `@supports (backdrop-filter:blur(8px)){.toast{background:rgba(29,29,36,.72);backdrop-filter:blur(8px) saturate(120%)}}`.
8. **Custom controls.** `select{appearance:none;height:34px;padding:0 30px 0 10px;border:1px solid var(--line);border-radius:var(--r-ctl);background:var(--bg) url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' fill='none' stroke='%2382828E' stroke-width='1.5'%3E%3Cpath d='M2 4l4 4 4-4'/%3E%3C/svg%3E") no-repeat right 10px center}`.
9. **Custom scrollbars** (base layer) + `scrollbar-gutter:stable`: 10 px thumb, 2 px inset via `background-clip:content-box`, no shift when one appears. `--scroll-thumb:#3A3A45` is new and used nowhere else.
10. **Breakpoints**, in UI-SPEC compression order: `(max-width:1039px)` drop `Indexer` · `(max-width:979px)` drop `Seeds` · `(max-width:1023px)` sidebar → 64 px icon rail (labels hidden, title tooltips), stats 4 → 2×2 · `(max-width:999px)` hide header subtitle. Fixed-width columns, pills, percentages, byte counts and button rows never wrap or ellipsize at any width.
## 3. Component CSS contracts
```css
.app{display:grid;grid-template-columns:232px minmax(0,1fr);grid-template-rows:56px minmax(0,1fr) 32px; /* grid, never fixed — survives zoom */
  grid-template-areas:"side head" "side main" "side status";height:100dvh;background:var(--bg)}
.side{grid-area:side;display:flex;flex-direction:column;background:var(--surface);border-right:1px solid var(--line)}
.head{grid-area:head;display:flex;align-items:center;justify-content:space-between;padding:0 24px;border-bottom:1px solid var(--line)}
.main{grid-area:main;overflow-y:auto;overflow-x:hidden;padding:20px 24px 24px} .page{max-width:1160px;margin-inline:auto}
.statusbar{grid-area:status;display:flex;align-items:center;justify-content:space-between;padding:0 24px;border-top:1px solid var(--line);color:var(--text-3);font-size:12px}
.brand{height:56px;display:flex;align-items:center;gap:8px;padding:0 16px} .brand::before{content:"";width:3px;height:18px;border-radius:2px;background:var(--accent)}
.brand__pro{font-size:11px;line-height:1.273;color:var(--text-3);border:1px solid var(--line);border-radius:var(--r-chip);padding:2px 5px}
.nav{display:flex;flex-direction:column;gap:8px;padding:8px 10px} .nav svg{width:16px;height:16px;color:var(--text-3)}
.nav a{position:relative;display:flex;align-items:center;gap:10px;height:34px;padding:0 10px;border-radius:var(--r-ctl);color:var(--text-2);
  transition:background-color var(--dur-hover) var(--ease-out),color var(--dur-hover) var(--ease-out)}
.nav a:hover{background:var(--hover);color:var(--text)} .nav a[aria-current="page"]{background:var(--tint-accent);color:var(--text);font-weight:600}
.nav a[aria-current="page"] svg{color:var(--accent)} .nav a[aria-current="page"]::before{content:"";position:absolute;left:0;top:0;bottom:0;width:3px;border-radius:0 2px 2px 0;background:var(--accent)}
.side__foot{margin-top:auto;padding:12px 16px;display:grid;gap:6px;font-size:11px;color:var(--text-3)}
.pill{display:inline-flex;align-items:center;gap:6px;height:22px;padding:0 8px;border-radius:var(--r-ctl);font-size:12px;line-height:1.333;white-space:nowrap}
.pill .dot{width:6px;height:6px;border-radius:var(--r-full);background:currentColor} /* hollow dot on queued/cancelled → never colour-only */
.pill[data-state="queued"],.pill[data-state="canceled"]{background:var(--tint-neutral);color:var(--text-2)}
.pill[data-state="queued"] .dot,.pill[data-state="canceled"] .dot{background:transparent;box-shadow:inset 0 0 0 1px currentColor}
.pill[data-state="waiting"]{background:var(--tint-info);color:var(--info)} .pill[data-state="downloading"]{background:var(--tint-accent);color:var(--accent)}
.pill[data-state="done"]{background:var(--tint-ok);color:var(--ok)} .pill[data-state="failed"]{background:var(--tint-danger);color:var(--danger)}
.btn{display:inline-flex;align-items:center;justify-content:center;gap:8px;height:34px;padding:0 14px;border-radius:var(--r-ctl);font-size:13px;line-height:1.385;
  transition:background-color var(--dur-hover) var(--ease-out),border-color var(--dur-hover) var(--ease-out),color var(--dur-hover) var(--ease-out)}
.btn--sm{height:28px;padding:0 10px;font-size:12px} .btn svg{width:16px;height:16px}
.btn--primary{background:var(--accent);color:var(--on-accent);font-weight:600} .btn--primary:hover{background:var(--accent-hover)} .btn--primary:active{background:var(--accent-press);transform:translateY(1px)}
.btn--secondary{background:transparent;border:1px solid var(--line-strong);color:var(--text)} .btn--secondary:hover{background:var(--hover);border-color:var(--line-strong-hover)}
.btn--ghost{background:transparent;color:var(--text-2)} .btn--ghost:hover{background:var(--hover);color:var(--text)}
.btn--danger{background:transparent;color:var(--danger)} .btn--danger:hover{background:var(--tint-danger)} .btn--danger-solid{background:var(--danger);color:var(--on-accent);font-weight:600}
.btn--icon{width:32px;padding:0} .btn:disabled{background:var(--disabled);color:var(--text-3);opacity:.55;cursor:not-allowed;transform:none}
.input{height:34px;padding:0 10px;background:var(--bg);border:1px solid var(--line);border-radius:var(--r-ctl);box-shadow:var(--inset-shade);font-size:13px;color:var(--text)}
.input::placeholder{color:var(--text-3)} .input:hover{border-color:var(--line-hover)} .input:focus{border-color:var(--accent)} .input:focus-visible{outline:2px solid var(--ring);outline-offset:2px} .input[aria-invalid="true"]{border-color:var(--danger)}
.field{display:grid;gap:6px} .field__label{font-size:12px;line-height:1.333;color:var(--text-2)} .field__hint,.field__error{font-size:11px;line-height:1.273} .field__hint{color:var(--text-3)} .field__error{color:var(--danger)}
.field-row{display:grid;grid-template-columns:180px minmax(0,1fr);gap:12px;align-items:start} /* Ajustes label column */
.input-wrap{position:relative} .input--password{padding-right:44px;font-family:var(--font-num)} .input-wrap .btn--reveal{position:absolute;right:8px;top:3px;width:28px;height:28px}
.seg{display:inline-flex;gap:2px;height:32px;padding:2px;background:var(--bg);border:1px solid var(--line);border-radius:var(--r-ctl)}
.seg button{min-width:88px;height:28px;padding:0 10px;border-radius:var(--r-chip);font-size:12px;color:var(--text-2);transition:background-color var(--dur-hover) var(--ease-out),color var(--dur-hover) var(--ease-out)}
.seg button:hover{background:var(--elevated)} .seg button:nth-child(2){min-width:96px} /* fits Real-Debrid */
.seg button[aria-checked="true"]{background:var(--tint-accent);box-shadow:inset 0 0 0 1px var(--accent);color:var(--accent);font-weight:600}
.bar{height:6px;border-radius:3px;background:var(--track);overflow:hidden} .bar__fill{height:100%;min-width:6px;border-radius:3px;background:var(--fill);transition:width var(--dur-progress) linear}
.bar--indeterminate .bar__fill{width:30%;background:var(--sheen);animation:bar-sweep var(--dur-shimmer) linear infinite}
@keyframes bar-sweep{from{transform:translateX(-110%)}to{transform:translateX(380%)}}
.stats{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));background:var(--surface);border:1px solid var(--line);border-radius:var(--r-card)} /* one panel, no cards-in-cards */
.stat{position:relative;height:76px;padding:16px;display:grid;gap:4px;align-content:center} .stat+.stat::before{content:"";position:absolute;left:0;top:12px;bottom:12px;width:1px;background:var(--line)}
.stat__value{font-weight:600;font-size:28px;line-height:1.143;letter-spacing:-.01em;font-variant-numeric:tabular-nums}
.tbl{width:100%;border-collapse:separate;border-spacing:0;table-layout:fixed}
.tbl th{position:sticky;top:0;z-index:1;height:32px;padding:0 8px;text-align:left;font-weight:400;font-size:11px;line-height:1.273;color:var(--text-3);background:var(--surface);box-shadow:0 1px 0 var(--line)}
.tbl td{height:40px;padding:8px 10px;border-bottom:1px solid var(--line);font-size:13px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.tbl tbody tr:nth-child(even){background:var(--zebra)} .tbl tbody tr:hover{background:var(--hover)} .tbl tbody tr[aria-selected="true"]{background:var(--selected);box-shadow:inset 2px 0 0 var(--accent)}
.tbl .c-size{width:88px} .tbl .c-seeds{width:64px} .tbl .c-indexer{width:120px} .tbl .c-action{width:96px;text-align:right}
.empty{max-width:320px;margin:72px auto 0;text-align:center} .empty svg{width:32px;height:32px;margin:0 auto 16px;color:var(--text-3)}
.empty h3{font-weight:600;font-size:15px;line-height:1.333;margin-bottom:6px} .empty p{font-size:12px;line-height:1.333;color:var(--text-3);margin-bottom:20px}
.skeleton{height:40px;background:var(--hover);border-radius:0;opacity:.9;animation:skeleton-pulse var(--dur-shimmer) ease-in-out infinite} /* opacity pulse, NOT a gradient sweep */
@keyframes skeleton-pulse{50%{opacity:.55}}
.toasts{position:fixed;right:24px;bottom:56px;z-index:40;display:flex;flex-direction:column;gap:8px;width:360px;pointer-events:none}
.toast{position:relative;display:flex;gap:10px;align-items:flex-start;min-height:44px;padding:12px 12px 12px 14px;border-radius:var(--r-panel);background:var(--elevated);
  border:1px solid var(--line);box-shadow:var(--shadow-1);pointer-events:auto;animation:toast-in 180ms var(--ease-out) both}
.toast::before{content:"";position:absolute;left:0;top:0;bottom:0;width:3px;border-radius:10px 0 0 10px;background:var(--ok)} .toast--error::before{background:var(--danger)}
.toast.is-leaving{animation:toast-out var(--dur-toast-out) var(--ease-in) both} @keyframes toast-in{from{opacity:0;transform:translateY(8px)}} @keyframes toast-out{to{opacity:0;transform:translateY(-8px)}}
.banner{display:flex;align-items:center;gap:12px;min-height:44px;padding:12px 14px;border-radius:var(--r-card);font-size:12px}
.banner--error{background:var(--tint-danger);box-shadow:inset 0 0 0 1px rgba(255,92,99,.35)} .banner--info{background:var(--tint-info);box-shadow:inset 0 0 0 1px rgba(107,166,255,.35)}
```
## 4. Motion spec
| Interaction | Duration | Easing | Animates |
|---|---|---|---|
| Hover in / out (fill, text, border) | `--dur-hover:120ms` | `--ease-out` | `background-color,color,border-color` |
| Press feedback | `--dur-press:80ms` | `--ease-out` | `transform:translateY(1px)` + pressed fill |
| Focus ring appear | `--dur-focus:80ms` | linear | `outline-color` (usually 0 — draw instantly) |
| Screen / tab switch | `--dur-tab:180ms` | `cubic-bezier(.33,1,.68,1)` | `opacity` + `translateY(4px)`; never size |
| Toast in / out | 180ms / `--dur-toast-out:120ms` | `--ease-out` / `--ease-in` | `opacity`,`translateY(±8px)` |
| Progress width | `--dur-progress:250ms` | `linear` | `width` — the only layout animation allowed |
| Indeterminate sweep / skeleton pulse | `--dur-shimmer:1200ms` | `linear` / `ease-in-out` | `transform` / `opacity` |
Never > 250 ms for a state change, no bounce, no staggered row reveals (dense data must read instantly), no `will-change`, no rAF loop. The reduced-motion fallback is the `@media` block in §1 — nothing else to write.
## 5. Accessibility
- **Focus ring:** `outline:2px solid var(--ring); outline-offset:2px` on `:focus-visible` only (UI-SPEC 3.6/§4); mouse clicks show none. Never clipped: leave ≥ 3 px padding in every card and scroll container. `forced-colors` fallback included; `:focus` never sets `outline:none` without the replacement.
- **Inputs:** accent border on `:focus`, full ring only on `:focus-visible` — reconciles UI-SPEC 3.7 (both) with §4 (keyboard-only ring).
- **Keyboard model:** Tab follows visual order (sidebar → header actions → content → status bar). `Ctrl+1…4` switches screen and moves focus to the page `<h1>`; `Enter` submits the focused form or activates the focused row (`↑`/`↓` move row focus); `Esc` dismisses toast, tooltip and overlay; `←`/`→` move the segmented control (`role="radiogroup"`). No shortcut without a visible equivalent.
- **ARIA:** sidebar `<nav aria-label="Secciones">` + `aria-current="page"` (screens, not tabpanels; if a real tablist is used: `role="tablist"`/`tab`/`tabpanel`, `aria-selected`, arrow keys). Table: `<caption class="sr-only">`, `scope="col"`, `aria-sort`, `aria-busy` on `tbody`. Progress: `role="progressbar"` + `aria-valuemin/max/now` + `aria-valuetext="42 %, 1,2 GB de 8,4 GB, 24,6 MB/s"` (omit `aria-valuenow` when indeterminate). Toasts `role="status" aria-live="polite"`; blocking errors `role="alert"`; result count `aria-live="polite"`.
- **Contrast (measured in UI-SPEC 1.1 — re-verify rendered):** `--text` 16.41:1 on surface, `--text-2` 7.61:1, `--text-3` 4.84:1, accent-on-tint 8.46:1, danger-on-tint 5.11:1, `--line-strong` 3.45:1 for control outlines. Disabled text is exempt but still distinguishable (0.55 alpha on `--disabled`).
- **Never colour-only:** every pill has dot shape (filled/hollow) **and** a word; progress always shows `42 %` + bytes + speed; seeds ≤ 3 keep the numeral and gain `<span class="sr-only"> pocos</span>` + `title="Menos de 4 fuentes"`; validation adds icon + `aria-invalid` + `.field__error`; the selected row gets the 2 px rail, not a hue shift alone.
## 6. Microcopy (Spanish)
Sentence case; buttons = imperative verb + object; Spanish comma decimals and `·` separators; in-progress uses `…` never `...`; quoted titles in `«»`; error = what happened + next step, never a code; no `!`, no ALL CAPS, no "Por favor", no second-person plural.

| Case | Exact string |
|---|---|
| Empty transfers (first use) | Título `Aún no hay transferencias` · cuerpo `Busca un título, elige un resultado y pulsa «Añadir».` · botón `Ir a Buscar` |
| Empty search | Título `Sin resultados para «la casa del dragón»` · cuerpo `Prueba con menos palabras o revisa la URL de Jackett en Ajustes.` · botón `Revisar Ajustes` |
| Empty after filter | `Ningún resultado coincide con «x»` + ghost `Limpiar filtros` |
| Missing token (blocking) | `Falta el token de TorBox. Añádelo en Ajustes › Debrid y vuelve a intentarlo.` |
| Save error | `No se pudieron guardar los ajustes: el Administrador de credenciales rechazó el token. Verifica el token en Ajustes › Debrid.` |
| Add error | `No se pudo añadir «La casa del dragón T03E02»: el debrid no aceptó el enlace magnet. Revisa el token y reintenta.` |
| Success toast | `Añadido: La casa del dragón T03E02 (TorBox) · 1,4 GB` |
| Status labels | `En cola` · `Esperando al debrid` · `Descargando 42 %` · `Completada` · `Fallida` · `Cancelada` |
| Button labels | `Añadir` `Reintentar` `Cancelar` `Quitar` `Buscar` `Guardar ajustes` `Ir a Buscar` `Limpiar filtros` `Revisar Ajustes` `Mostrar token` / `Ocultar token` |
| Counters | `12 resultados · Jackett respondió en 840 ms` · `Sincronizado: 3 cambios en 2 s` · `N en la lista · M activas` |

Unknown values render `—` in `--font-num`, never an invented number; zero renders `0`. Loading keeps the verb (`Guardar ajustes` + 14 px spinner), never "Cargando…".
## 7. Anti-patterns for Tauri/WebView2 desktop UIs (max 10)
1. **Web fonts / FOUT-FOIT.** No `@font-face`, no download: the `--font-ui` stack already exists on Windows and a fallback swap reflows every row.
2. **Scrollbar layout shift.** Always `scrollbar-gutter:stable` on the scroller; never `overflow:hidden` on `body` to hide it.
3. **Hover-only affordances.** Row actions and labels stay present (dim instead): hover reveals break keyboard use and jump layout (UI-SPEC §6).
4. **`position:fixed` for header/sidebar/status bar.** Breaks on zoom and nested scroll; the shell is a grid. `fixed` is allowed only for `.toasts`.
5. **Native-looking controls.** `appearance:none` on select and segmented, custom password reveal, no default blue focus ring, no OS checkbox look.
6. **White flash / light autofill on dark.** `color-scheme:dark` plus `:-webkit-autofill{-webkit-text-fill-color:var(--text);-webkit-box-shadow:0 0 0 40px var(--bg) inset}`.
7. **Animating layout.** Only `.bar__fill` width transitions; everything else uses `transform`/`opacity` or jank follows.
8. **`100vh` and blocked zoom.** `100dvh`, `minmax(0,1fr)` tracks (without them children never scroll), never `user-scalable=no`.
9. **Selection and cursor noise.** `user-select:none` only on chrome (nav, buttons, pills); body text stays selectable; no custom cursors.
10. **Icon-only destructive actions / unlabelled state.** `Quitar` and `Cancelar` keep text; icon buttons need `aria-label` + tooltip; no spinner replaces a label.
## 8. Definition of done (reviewer applies it to the rendered window)
1. `grep -E "#[0-9A-Fa-f]{6}"` matches **only** `styles/tokens.css`; no `@font-face`, no `node_modules`, exactly two stylesheets linked.
2. First press of Tab reaches a control with a 2 px accent ring, unclipped, on every screen.
3. At 940×600 there is no horizontal scrollbar; sidebar is a 64 px rail (≤ 1023), `Indexer` gone (≤ 1039), `Seeds` gone (≤ 979), subtitle gone (≤ 999), stats 2×2.
4. Scrolling 200 results keeps the header pinned, opaque, with a 1 px hairline under it.
5. No layout shift when a pill changes state, progress ticks, or an error banner appears.
6. Toast lands bottom-right above the status bar, auto-dismisses at 5 s (success) and persists (error), announced by `aria-live`.
7. Hover = 120 ms fill/text change, press = 1 px offset + darker fill, zero bounce anywhere.
8. With Windows "Animation effects" off, only progress and the indeterminate sweep still move.
9. Rendered contrast re-measured: `--text-3` on `--surface` ≥ 4.5:1, accent pill ≥ 4.5:1, control outlines ≥ 3:1.
10. All four screens show first-use, loading (40 px skeletons), empty, error-with-retry and partial states — none is happy-path only.
11. Copy check: sentence case, `«»`, `…`, comma decimals, zero `!`, no English, no raw error codes.
12. Exactly one amber primary button per screen; every disabled control explains its unlock condition in a tooltip.

### Deliberate reconciliations with UI-SPEC.md (state these in review, do not "fix" them back)
- **Motion:** UI-SPEC 1.5's 100 ms in / 140 ms out hover and 60 ms press collapse to one `--dur-hover:120ms` and `--dur-press:80ms`; one transition serves both directions. Progress 250 ms and shimmer 1.2 s untouched.
- **New tokens:** `--scroll-thumb:#3A3A45` (scrollbars only), `--shadow-1/-2` (elevated layer only), `--sheen` (indeterminate bar only); `--zebra/--selected/--disabled` already named in UI-SPEC 3.10/3.6, now real tokens.
- **Input focus:** accent border on `:focus` + ring only on `:focus-visible` (3.7 asked for both; §4 restricts the ring to keyboard).
- **Seeds ≤ 3:** keeps its numeral and gains screen-reader text, because 3.10 made that state colour-only.
