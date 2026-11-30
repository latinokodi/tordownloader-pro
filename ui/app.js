/* TorDownloader PRO — Tauri frontend (vanilla ES modules, no build step).
 *
 * Mirrors the Electron renderer's structure and behaviour: BUSCAR / TRANSFERENCIAS
 * / DISCOVER / REGISTROS + CONFIGURACIÓN modal, uppercase mono labels, toasts.
 * All privileged work goes through Tauri commands; this file only renders.
 */

const tauri = window.__TAURI__;
if (!tauri) {
  document.body.innerHTML =
    '<div class="empty-state failed"><p>No se pudo cargar la API de Tauri.</p></div>';
  throw new Error('Tauri API unavailable');
}
const invoke = tauri.core.invoke;

// ───────────────────────────────── state ─────────────────────────────────

const state = {
  view: 'search',
  appInfo: null,
  settingsView: null,
  transfers: [],
  results: [],
  resultKinds: {},
  tmdbResults: [],
  tmdbKind: 'series',
  comet: null,
  log: [],
  busy: { magnet: false, search: false, discover: false, save: false, sync: false },
  cloudflare: { active: false, host: null, seenError: false, opening: false },
  preview: false,
};

const $ = (id) => document.getElementById(id);

// ───────────────────────────────── helpers ───────────────────────────────

function fmtBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value >= 1024 ** 3) return `${(value / 1024 ** 3).toFixed(2)} GB`;
  if (value >= 1024 ** 2) return `${(value / 1024 ** 2).toFixed(2)} MB`;
  if (value >= 1024) return `${(value / 1024).toFixed(0)} KB`;
  return `${value} B`;
}

function fmtSize(sizeBytes) {
  const value = Number(sizeBytes) || 0;
  if (!value) return '?';
  const gb = value / 1024 ** 3;
  return gb >= 1 ? `${gb.toFixed(2)} GB` : `${(value / 1024 ** 2).toFixed(2)} MB`;
}

function escapeHtml(text) {
  return String(text ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;');
}

function log(message, level = 'info') {
  const stamp = new Date().toLocaleTimeString('es-ES', { hour12: false });
  state.log.push({ stamp, message: String(message), level });
  if (state.log.length > 400) state.log.shift();
  if (state.view === 'logs') renderLogs();
}

let toastTimer = null;
function toast(message, type = 'success') {
  const node = $('toast');
  node.textContent = message;
  node.className = `toast visible ${type}`;
  log(message, type === 'error' ? 'error' : 'success');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.classList.remove('visible'), 3200);
}

/** One sentence describing an add, distinguishing the three real outcomes. */
function addToastMessage(outcome) {
  if (outcome.duplicate) return `«${outcome.name}» ya estaba en la lista`;
  if (outcome.queued) {
    return `«${outcome.name}» esperaba en la cola del debrid — seguimiento recuperado`;
  }
  return `Añadido: ${outcome.name} (${outcome.provider_label})`;
}

async function call(command, args = {}) {
  try {
    return await invoke(command, args);
  } catch (error) {
    const message = typeof error === 'string' ? error : (error?.message ?? String(error));
    throw new Error(message);
  }
}

/** Cloudflare verification banner under the search form (see `src/cloudflare.rs`). */
function ensureCloudflareBanner() {
  let banner = $('cloudflare-banner');
  if (banner) return banner;
  const form = $('search-form');
  if (!form) return null;
  banner = document.createElement('div');
  banner.id = 'cloudflare-banner';
  banner.className = 'glass-panel result-row';
  banner.style.marginBottom = '16px';
  banner.innerHTML =
    '<div class="result-main">' +
    '<div class="result-meta"><span class="accent" id="cloudflare-banner-title">Cloudflare pidió verificación</span></div>' +
    '<div id="cloudflare-banner-detail" style="margin-top:6px"></div>' +
    '<div style="margin-top:10px">' +
    '<button type="button" class="btn btn-xs btn-accent" id="cloudflare-banner-button">Resolver verificación</button>' +
    '</div></div>';
  form.insertAdjacentElement('afterend', banner);
  $('cloudflare-banner-button').addEventListener('click', openCloudflareVerification);
  return banner;
}

function renderCloudflareBanner() {
  // The banner lives in the search view, right under the search form.
  if (state.view !== 'search') {
    $('cloudflare-banner')?.remove();
    return;
  }
  const wanted = state.cloudflare.active || state.cloudflare.seenError;
  const banner = $('cloudflare-banner');
  if (!wanted) {
    if (banner) banner.remove();
    return;
  }
  if (!ensureCloudflareBanner()) return;

  const { active, host } = state.cloudflare;
  $('cloudflare-banner-title').textContent = host
    ? `Cloudflare pidió verificación · ${host}`
    : 'Cloudflare pidió verificación';
  $('cloudflare-banner-detail').textContent = active
    ? 'Completa el desafío en la ventana y la búsqueda continúa sola.'
    : 'La verificación no se completó. Abre la ventana y completa el desafío para continuar.';
  const button = $('cloudflare-banner-button');
  button.disabled = active || state.cloudflare.opening;
  button.textContent = active
    ? 'Verificación en curso…'
    : state.cloudflare.opening
      ? 'Abriendo…'
      : 'Resolver verificación';
}

/** Poll the backend: is a verification window open? */
async function refreshCloudflarePending() {
  try {
    const pending = await call('cloudflare_pending');
    const nextHost = pending.host ?? null;
    const nextActive = Boolean(pending.active);
    const wasActive = state.cloudflare.active;
    const previousHost = state.cloudflare.host;
    state.cloudflare.active = nextActive;
    state.cloudflare.host = nextHost;

    // A window that closed without leaving a cookie was cancelled or timed out:
    // keep the banner (with its reopen button) so the user can retry.
    if (wasActive && !nextActive && previousHost) {
      try {
        const status = await call('cloudflare_status');
        const solved = (status.cached_hosts ?? []).includes(previousHost);
        if (!solved) {
          state.cloudflare.seenError = true;
          state.cloudflare.host = previousHost;
        }
      } catch {
        // Status is best effort; the banner still follows `active`.
      }
    }
    if (nextActive) state.cloudflare.seenError = false;
    renderCloudflareBanner();
  } catch {
    // Older backend without the command: nothing to show.
  }
}

/** Banner button: open the visible verification window without a new search. */
async function openCloudflareVerification() {
  if (state.cloudflare.opening || state.cloudflare.active) return;
  state.cloudflare.opening = true;
  renderCloudflareBanner();
  try {
    await call('cloudflare_open');
    state.cloudflare.seenError = false;
    await refreshCloudflarePending();
  } catch (error) {
    toast(`No se pudo abrir la verificación: ${error.message}`, 'error');
  } finally {
    state.cloudflare.opening = false;
    renderCloudflareBanner();
  }
}

const STATUS = {
  queued: { label: 'En cola', cls: 'status-pending' },
  pending: { label: 'Esperando al debrid', cls: 'status-scraping' },
  downloading: { label: 'Descargando', cls: 'status-pending' },
  done: { label: 'Completada', cls: 'status-done' },
  failed: { label: 'Fallida', cls: 'status-failed' },
  cancelled: { label: 'Cancelada', cls: 'status-idle' },
};

/** Human explanation for the debrid's own state wording. */
function providerStateLabel(raw) {
  if (!raw) return '';
  const value = String(raw).trim().toLowerCase();
  if (value === 'stalled (no seeds)' || value === 'stalled (no peers)') {
    return 'Sin seeds: el debrid no encuentra de dónde descargar';
  }
  if (value === 'checking' || value === 'checkingresumedata') {
    return 'Comprobando archivos en el debrid';
  }
  if (value === 'metadl') return 'Obteniendo metadatos del torrent';
  if (value === 'waiting in the debrid queue') {
    return 'En la cola del debrid: empezará cuando se libere una ranura';
  }
  if (value === 'downloading') return 'El debrid está descargando el torrent';
  return value;
}

const isActive = (transfer) =>
  ['queued', 'pending', 'downloading'].includes(transfer.status);

function progressOf(transfer) {
  if (!transfer.bytes_total) return transfer.status === 'done' ? 100 : 0;
  return Math.max(0, Math.min(100, Math.round((transfer.bytes_done / transfer.bytes_total) * 100)));
}

// ───────────────────────────────── views ─────────────────────────────────

const VIEW_META = {
  search: { title: 'Panel de control', subtitle: 'Sistema de adquisición táctico activo' },
  downloads: { title: 'Transferencias', subtitle: 'Cola de descargas y estado del debrid' },
  discover: { title: 'Discover', subtitle: 'Catálogo TMDB y adquisición directa' },
  logs: { title: 'Registros', subtitle: 'Actividad de esta sesión' },
};

function renderChrome() {
  const info = state.appInfo;
  $('app-version').textContent = info ? `v${info.version}` : 'v…';
  if (info) {
    const ready = info.connected;
    $('provider-dot').className = `dot ${ready ? 'ready' : 'warn'}`;
    $('provider-label').textContent = ready
      ? `${info.provider_label} · conectado`
      : `${info.provider_label} · sin token`;
    $('provider-label').style.color = ready ? 'var(--success)' : 'var(--accent)';
    $('service-select').value = info.provider;
  }

  const cloud = state.transfers.filter((t) => !['done', 'cancelled'].includes(t.status)).length;
  const local = state.transfers.filter((t) => t.status === 'downloading').length;
  $('stat-cloud').textContent = String(cloud);
  $('stat-local').textContent = String(local);

  const badge = $('nav-badge');
  const total = state.transfers.length;
  badge.textContent = String(total);
  badge.classList.toggle('hidden', total === 0);

  const meta = VIEW_META[state.view];
  $('page-title').textContent = meta.title;
  $('page-subtitle').textContent = meta.subtitle;
  $('magnet-bar').classList.toggle('hidden', state.view !== 'search');

  document.querySelectorAll('.nav-item').forEach((item) => {
    item.classList.toggle('active', item.dataset.view === state.view);
  });
}

function render() {
  renderChrome();
  const content = $('content');
  content.classList.add('animate-fade');
  if (state.view === 'search') renderSearch(content);
  else if (state.view === 'downloads') renderDownloads(content);
  else if (state.view === 'discover') renderDiscover(content);
  else renderLogs();
  renderCloudflareBanner();
}

// ── BUSCAR ────────────────────────────────────────────────────────────────

function renderSearch(content) {
  const rows = state.results
    .map((result, index) => {
      const kind = state.resultKinds[index] ?? '';
      const target = result.magnet ?? (result.info_hash
        ? `magnet:?xt=urn:btih:${result.info_hash}&dn=${encodeURIComponent(result.title ?? '')}`
        : null);
      return `
        <div class="glass-panel result-row">
          <div class="result-main">
            <div class="result-title" title="${escapeHtml(result.title)}">${escapeHtml(result.title)}</div>
            <div class="result-meta">
              <span class="success">Seeds ${result.seeders ?? '—'}</span>
              <span style="color:var(--text-main)">Peers ${result.peers ?? '—'}</span>
              <span>${fmtSize(result.size_bytes)}</span>
              <span class="accent truncate">${escapeHtml(result.indexer ?? '')}</span>
            </div>
          </div>
          <div class="result-actions">
            <select class="select-field" data-kind="${index}" aria-label="Tipo">
              <option value=""${kind === '' ? ' selected' : ''}>Tipo —</option>
              <option value="movie"${kind === 'movie' ? ' selected' : ''}>Película</option>
              <option value="series"${kind === 'series' ? ' selected' : ''}>Serie</option>
            </select>
            <button class="btn btn-accent btn-sm" data-acquire="${index}" ${target ? '' : 'disabled'}>
              ${target ? 'Adquirir' : 'No disponible'}
            </button>
          </div>
        </div>`;
    })
    .join('');

  const body = rows
    ? `<div class="glass-panel" style="padding:16px"><div class="results-panel">${rows}</div></div>`
    : `<div class="glass-panel" style="padding:16px;min-height:360px"><div class="empty-state"><span class="glyph">⌕</span><p>Ingrese una búsqueda para encontrar torrents</p></div></div>`;

  content.innerHTML = `
    <form class="search-form" id="search-form" autocomplete="off">
      <input class="input-field flex-1" id="search-input" placeholder="Buscar… (ej. la casa del dragón)" />

      <button type="submit" class="btn btn-accent">Iniciar búsqueda</button>
      <select class="select-field" id="search-service" aria-label="Servicio">
        <option value="torbox">TorBox</option>
        <option value="realdebrid">Real-Debrid</option>
      </select>
    </form>
    ${body}`;

  if (state.appInfo) {
    $('search-service').value = state.appInfo.provider;
  }

  $('search-form').addEventListener('submit', async (event) => {
    event.preventDefault();
    // A new search supersedes any previous Cloudflare hint; a live
    // verification window keeps its banner.
    state.cloudflare.seenError = false;
    renderCloudflareBanner();
    const query = $('search-input').value.trim();
    if (!query || state.busy.search) return;
    state.busy.search = true;
    log(`Búsqueda: «${query}»`);
    try {
      // Same as the Electron build: a plain title search, no type/season asked.
      state.results = await call('search', { query });
      state.resultKinds = {};
      log(`Búsqueda completada: ${state.results.length} resultados`, 'success');
      // Clear the spinner before rendering, otherwise the "consultando
      // indexadores" banner stays on screen after the results arrive.
      state.busy.search = false;
      render();
    } catch (error) {
      const message = String(error?.message ?? error);
      toast(`No se pudo buscar: ${message}`, 'error');
      // Cloudflare is solved by the person in a visible window; offer to open it
      // directly so the search can be retried without waiting for the next one.
      if (/cloudflare/i.test(message)) {
        state.cloudflare.seenError = true;
        refreshCloudflarePending();
        renderCloudflareBanner();
      }
    } finally {
      state.busy.search = false;
    }
  });

  if (state.busy.search) {
    const form = $('search-form');
    form.insertAdjacentHTML(
      'afterend',
      '<div class="glass-panel result-row" style="margin-bottom:16px"><div class="result-main"><div class="result-meta"><span class="spin"></span><span class="accent">Consultando indexadores…</span></div></div></div>',
    );
  }

  content.querySelectorAll('[data-kind]').forEach((select) => {
    select.addEventListener('change', (event) => {
      state.resultKinds[event.target.dataset.kind] = event.target.value;
    });
  });

  content.querySelectorAll('[data-acquire]').forEach((button) => {
    button.addEventListener('click', async () => {
      const index = Number(button.dataset.acquire);
      const result = state.results[index];
      const magnet = result.magnet ?? (result.info_hash
        ? `magnet:?xt=urn:btih:${result.info_hash}&dn=${encodeURIComponent(result.title ?? '')}`
        : null);
      if (!magnet) return;
      const kind = state.resultKinds[index] ?? '';
      button.disabled = true;
      button.textContent = 'Añadiendo…';
      try {
        const outcome = await call('add_magnet', {
          magnet,
          kind,
          season: null,
          episode: null,
        });
        toast(addToastMessage(outcome), outcome.queued || outcome.duplicate ? 'warn' : 'success');
        await refreshTransfers();
      } catch (error) {
        toast(`No se pudo añadir: ${error.message}`, 'error');
        button.disabled = false;
        button.textContent = 'Adquirir';
      }
    });
  });
}

// ── TRANSFERENCIAS ────────────────────────────────────────────────────────

function renderDownloads(content) {
  const cards = state.transfers.map(downloadCard).join('');
  const empty = state.transfers.length
    ? ''
    : '<div class="empty-state" style="min-height:320px"><span class="glyph">⇅</span><p>No hay transferencias todavía</p></div>';

  content.innerHTML = `
    <div class="glass-panel transfers-panel" style="min-height:calc(100vh - 260px)">
      <div class="transfers-head">
        <span class="queue-title">Cola activa</span>
        <div class="transfers-head-actions">
          <button class="btn btn-xs" id="btn-clear-completed">Limpiar completadas</button>
        </div>
      </div>
      ${empty}
      ${cards}
    </div>`;

  $('btn-clear-completed').addEventListener('click', async () => {
    try {
      const removed = await call('clear_completed');
      toast(`${removed} transferencias eliminadas`, 'success');
      await refreshTransfers();
    } catch (error) {
      toast(`No se pudo limpiar: ${error.message}`, 'error');
    }
  });

  content.querySelectorAll('[data-action]').forEach((button) => {
    button.addEventListener('click', async () => {
      const { id, action } = button.dataset;
      button.disabled = true;
      try {
        const message = await call('transfer_action', { id: Number(id), action });
        toast(message, 'success');
        await refreshTransfers();
      } catch (error) {
        toast(`Error: ${error.message}`, 'error');
        button.disabled = false;
      }
    });
  });
}

function downloadCard(transfer) {
  const meta = STATUS[transfer.status] ?? STATUS.queued;
  const active = isActive(transfer);
  const progress = progressOf(transfer);
  const fillClass =
    transfer.status === 'done' ? 'done' : transfer.status === 'failed' ? 'failed' : '';
  const progressLabel =
    transfer.bytes_total > 0
      ? `${fmtBytes(transfer.bytes_done)} / ${fmtBytes(transfer.bytes_total)}`
      : '—';

  const controls = active
    ? `<button class="btn btn-warning btn-icon" data-action="cancel" data-id="${transfer.id}" title="Cancelar" aria-label="Cancelar">⏹</button>`
    : `<button class="btn btn-danger btn-icon" data-action="remove" data-id="${transfer.id}" title="Quitar" aria-label="Quitar">✕</button>`;

  // Show retry whenever the provider/worker reported a problem, even if the row
  // is back to "queued": otherwise a row with an error had no way to be retried.
  const retry = transfer.error
    ? `<button class="btn btn-accent btn-xs" data-action="retry" data-id="${transfer.id}">Reintentar</button>`
    : '';

  const error = transfer.error
    ? `<div class="card-error">${escapeHtml(transfer.error)}</div>`
    : '';

  // Why nothing is moving: the debrid's own state, spelled out. Without this a
  // stalled torrent just sat at "Esperando al debrid" with no explanation.
  const providerNote =
    !transfer.error && transfer.provider_state
      ? `<div class="card-note">${escapeHtml(providerStateLabel(transfer.provider_state))}</div>`
      : '';

  const episodeTag =
    transfer.season && transfer.episode
      ? `<span>T${String(transfer.season).padStart(2, '0')}E${String(transfer.episode).padStart(2, '0')}</span>`
      : '';

  return `
    <article class="glass-panel download-card">
      <div class="card-controls">${retry}${controls}</div>
      <div>
        <h3 class="card-title" title="${escapeHtml(transfer.name)}">${escapeHtml(transfer.name)}</h3>
        <div class="card-meta">
          ${episodeTag}
          <span>${escapeHtml(transfer.provider_label)}</span>
          <span>${fmtBytes(transfer.bytes_total)}</span>
        </div>
      </div>
      <div class="card-status-row">
        <span class="${meta.cls.replace('status-', '') === 'done' ? 'success' : meta.cls.replace('status-', '') === 'failed' ? 'danger' : 'accent'}">${meta.label}</span>
        <strong class="accent">${progress}%</strong>
      </div>
      <div class="progress-track"><div class="progress-fill ${fillClass}" style="width:${progress}%"></div></div>
      <div class="card-grid">
        <div><span class="label">Debrid</span><span class="value">${escapeHtml(transfer.provider_label)}</span></div>
        <div><span class="label">Local</span><span class="value truncate" title="${escapeHtml(transfer.file_name ?? '')}">${escapeHtml(progressLabel)}</span></div>
      </div>
      ${error}
      ${providerNote}
    </article>`;
}

// ── DISCOVER ──────────────────────────────────────────────────────────────

function renderDiscover(content) {
  const cards = state.tmdbResults
    .map((hit) => {
      const poster = hit.poster
        ? `<img class="poster-img" src="${escapeHtml(hit.poster)}" alt="" loading="lazy" />`
        : '<div class="poster-img missing">SIN PÓSTER</div>';
      return `
        <article class="poster-card" data-title="${escapeHtml(hit.title)}">
          ${poster}
          <div class="poster-body">
            <div class="poster-title" title="${escapeHtml(hit.title)}">${escapeHtml(hit.title)}</div>
            <div class="poster-meta">
              <span>${hit.year ?? '—'}</span>
              <span class="accent">${Number(hit.rating ?? 0).toFixed(1)}</span>
            </div>
          </div>
        </article>`;
    })
    .join('');

  const body = cards
    ? `<div class="poster-grid">${cards}</div>`
    : `<div class="empty-state">
         <span class="glyph">◎</span>
         <p>${state.settingsView?.tmdb_key_set ? 'Busca un título para explorar TMDB' : 'Configura la clave de TMDB en Ajustes para explorar'}</p>
       </div>`;

  const cometChip = state.comet
    ? `Comet ${escapeHtml(state.comet.name)} v${escapeHtml(state.comet.version)} · Torrentio ✓`
    : 'Comet · manifiesto no disponible';

  content.innerHTML = `
    <form class="discover-form" id="discover-form" autocomplete="off">
      <input class="input-field flex-1" id="discover-input" placeholder="Explorar TMDB… (ej. la casa del dragón)" />
      <select class="select-field" id="discover-kind" aria-label="Tipo">
        <option value="series">Serie</option>
        <option value="movie">Película</option>
      </select>
      <input class="input-field" id="discover-season" placeholder="T" style="width:64px" />
      <input class="input-field" id="discover-episode" placeholder="E" style="width:64px" />
      <button type="submit" class="btn btn-accent">Explorar</button>
    </form>
    <div class="mono-label" style="margin-bottom:16px;color:var(--accent)">${cometChip}</div>
    ${body}`;

  $('discover-kind').value = state.tmdbKind;

  $('discover-form').addEventListener('submit', async (event) => {
    event.preventDefault();
    const query = $('discover-input').value.trim();
    if (!query || state.busy.discover) return;
    state.tmdbKind = $('discover-kind').value;
    state.busy.discover = true;
    log(`Discover: «${query}» (${state.tmdbKind})`);
    try {
      state.tmdbResults = await call('tmdb_search', {
        query,
        kind: state.tmdbKind,
      });
      log(`Discover: ${state.tmdbResults.length} títulos`, 'success');
      render();
    } catch (error) {
      toast(`TMDB: ${error.message}`, 'error');
    } finally {
      state.busy.discover = false;
    }
  });

  content.querySelectorAll('.poster-card').forEach((card) => {
    card.addEventListener('click', async () => {
      const title = card.dataset.title ?? '';
      const season = Number($('discover-season').value) || null;
      const episode = Number($('discover-episode').value) || null;
      log(`Comet: buscando releases para «${title}»${season ? ` T${season}E${episode ?? ''}` : ''}`);
      card.style.opacity = '0.5';
      try {
        const streams = await call('search_sources', {
          title,
          kind: state.tmdbKind,
          season: state.tmdbKind === 'series' ? season : null,
          episode: state.tmdbKind === 'series' ? episode : null,
        });
        state.results = streams.map((stream) => ({
          title: stream.title,
          size_bytes: stream.size_bytes ?? 0,
          seeders: stream.seeders ?? 0,
          peers: stream.peers ?? 0,
          indexer: stream.indexer ?? 'Cometa',
          magnet: stream.magnet,
          info_hash: null,
          link: null,
        }));
        state.resultKinds = {};
        state.view = 'search';
        render();
        toast(`${streams.length} releases de Comet para «${title}»`, 'success');
      } catch (error) {
        toast(`Comet: ${error.message}`, 'error');
      } finally {
        card.style.opacity = '';
      }
    });
  });
}

// ── REGISTROS ─────────────────────────────────────────────────────────────

function renderLogs() {
  const content = $('content');
  const lines = state.log
    .map(
      (entry) =>
        `<div class="log-line ${entry.level}"><span class="log-time">${entry.stamp}</span><span>${escapeHtml(entry.message)}</span></div>`,
    )
    .join('');
  content.innerHTML = `
    <div class="glass-panel log-panel" style="min-height:calc(100vh - 300px)">
      ${lines || '<div class="mono-label">Sin actividad todavía</div>'}
    </div>`;
}

// ───────────────────────────────── data ──────────────────────────────────

async function refreshTransfers() {
  try {
    state.transfers = await call('list_transfers');
    renderChrome();
    if (state.view === 'downloads') render();
  } catch (error) {
    log(`No se pudieron leer las transferencias: ${error.message}`, 'error');
  }
}

async function loadSettings() {
  state.settingsView = await call('get_settings');
  return state.settingsView;
}

async function refreshAppInfo() {
  state.appInfo = await call('app_info');
  state.preview = Boolean(state.appInfo.preview);
  if (state.appInfo.initial_view) {
    const view = String(state.appInfo.initial_view);
    if (VIEW_META[view]) state.view = view;
  }
}

// ─────────────────────────────── settings ────────────────────────────────

// ── TMDB key validation ─────────────────────────────────────────────────
let tmdbStatusTimer = null;

function setTmdbStatus(kind, text) {
  const node = $('tmdb-status');
  if (!node) return;
  node.className = `field-hint validate-status ${kind}`;
  node.textContent = text;
}

async function validateTmdbKey(overrideKey) {
  if (!$('tmdb-status')) return false;
  const typed = (overrideKey ?? $('set-tmdb').value ?? '').trim();
  setTmdbStatus('pending', 'Validando clave…');
  try {
    const result = await call('validate_tmdb_key', { key: typed.length ? typed : null });
    setTmdbStatus(result.ok ? 'ok' : 'bad', `${result.ok ? '✓' : '✗'} ${result.detail}`);
    log(`TMDB: ${result.detail}`, result.ok ? 'success' : 'error');
    return result.ok;
  } catch (error) {
    setTmdbStatus('bad', `✗ ${error.message}`);
    return false;
  } finally {
    // No button to reset: the status line itself is the only feedback.
  }
}

function scheduleTmdbValidation() {
  clearTimeout(tmdbStatusTimer);
  const typed = $('set-tmdb').value.trim();
  if (!typed) {
    setTmdbStatus(
      '',
      state.settingsView?.tmdb_key_set
        ? 'Hay una clave guardada · pega una nueva para comprobarla'
        : '',
    );
    return;
  }
  if (typed.length < 16) {
    setTmdbStatus('pending', 'La clave v3 de TMDB tiene 32 caracteres.');
    return;
  }
  tmdbStatusTimer = setTimeout(() => validateTmdbKey(typed), 700);
}
function openSettings() {
  loadSettings()
    .then((view) => {
      const s = view.settings;
      $('set-series').value = s.series_folder ?? '';
      $('set-movies').value = s.movies_folder ?? '';
      $('set-generic').value = s.destination_folder ?? '';
      $('set-provider').value = s.provider ?? 'torbox';
      $('set-slots').value = String(s.max_concurrent_downloads ?? 3);
      $('set-slots-value').textContent = String(s.max_concurrent_downloads ?? 3);
      $('set-auto-remove').checked = Boolean(s.auto_remove_completed);
      $('set-subs').checked = Boolean(s.subtitles_enabled);
      $('set-any-file').checked = Boolean(s.allow_any_file);
      $('set-subs-lang').value = s.subtitle_languages ?? 'es';
      $('set-torbox').value = '';
      $('set-rd').value = '';
      $('set-tmdb').value = '';
      $('set-torbox').placeholder = view.torbox_token_set ? 'definido ✓ · vacío = conservar' : 'sin configurar';
      $('set-rd').placeholder = view.realdebrid_token_set ? 'definido ✓ · vacío = conservar' : 'sin configurar';
      $('set-tmdb').placeholder = view.tmdb_key_set ? 'definido ✓ · vacío = conservar' : 'sin configurar';
      // Validation feedback: check the stored key immediately, and any typed
      // key live (debounced), so there is always a visible sign of validity.
      setTmdbStatus('', view.tmdb_key_set ? 'Comprobando la clave guardada…' : '');
      if (view.tmdb_key_set) {
        validateTmdbKey(null);
      } else {
        setTmdbStatus('', 'Sin clave configurada.');
      }
      authStop();
      authShowIdle(view);
      $('settings-modal').classList.remove('hidden');
      // Debug capture: jump to the metadata section so the TMDB validation
      // sign is visible in a screenshot (release builds never set this flag).
      if (state.appInfo?.open_settings) {
        const panel = document.querySelector('.modal-panel');
        if (panel) panel.scrollTop = panel.scrollHeight;
      }
    })
    .catch((error) => toast(`No se pudieron leer los ajustes: ${error.message}`, 'error'));
}

async function saveSettings(event) {
  event.preventDefault();
  if (state.busy.save) return;
  const view = state.settingsView;
  if (!view) return;
  state.busy.save = true;
  const settings = {
    ...view.settings,
    series_folder: $('set-series').value.trim(),
    movies_folder: $('set-movies').value.trim(),
    destination_folder: $('set-generic').value.trim(),
    provider: $('set-provider').value,
    max_concurrent_downloads: Number($('set-slots').value),
    auto_remove_completed: $('set-auto-remove').checked,
    subtitles_enabled: $('set-subs').checked,
    allow_any_file: $('set-any-file').checked,
    subtitle_languages: $('set-subs-lang').value.trim() || 'es',
  };
  const optional = (value) => (value.length ? value : null);
  try {
    await call('save_settings', {
      payload: {
        settings,
        torbox_token: optional($('set-torbox').value.trim()),
        realdebrid_token: optional($('set-rd').value.trim()),
        tmdb_key: optional($('set-tmdb').value.trim()),
      },
    });
    toast('Ajustes guardados', 'success');
    closeSettings();
    await refreshAppInfo();
    await loadSettings();
    render();
  } catch (error) {
    toast(`No se pudieron guardar los ajustes: ${error.message}`, 'error');
  } finally {
    state.busy.save = false;
  }
}

// ─────────────────── debrid token auth (device flow) ─────────────────────

// Token Auth: the provider shows a user code, the user approves it in a
// browser, and this loops `auth_poll` at the provider-suggested interval until
// a token is issued. The token never reaches JS: Rust writes it to the Windows
// Credential Manager and reports only `token_set` plus the account label.
const auth = { timer: null, device: null, provider: null };

function authStop() {
  if (auth.timer) clearInterval(auth.timer);
  auth.timer = null;
  auth.device = null;
  auth.provider = null;
}

function authLinkedFlag(view, provider) {
  if (!view) return false;
  return provider === 'realdebrid'
    ? Boolean(view.realdebrid_token_set)
    : Boolean(view.torbox_token_set);
}

function authShowIdle(view) {
  const provider = $('set-provider').value;
  const linked = authLinkedFlag(view, provider);
  $('auth-pending').classList.add('hidden');
  $('auth-linked').classList.toggle('hidden', !linked);
  $('btn-auth-start').classList.remove('hidden');
  $('btn-auth-start').textContent = linked ? 'Revincular cuenta' : 'Vincular cuenta';
  $('auth-account').textContent = linked ? 'Cuenta vinculada' : '';
}

function authShowCode(device, provider) {
  auth.device = device;
  auth.provider = provider;
  $('btn-auth-start').classList.add('hidden');
  $('auth-linked').classList.add('hidden');
  $('auth-pending').classList.remove('hidden');
  $('auth-code').textContent = device.user_code;
  const link = $('auth-url');
  link.href = device.verification_url;
  link.textContent = device.verification_url;
  $('auth-status').textContent = 'Esperando autorización…';
  const seconds = Math.max(5, Number(device.interval_secs) || 5);
  auth.timer = setInterval(() => authPollTick(), seconds * 1000);
}

async function authPollTick() {
  if (!auth.device) return;
  const provider = auth.provider;
  try {
    const result = await call('auth_poll', {
      provider,
      deviceCode: auth.device.device_code,
    });
    if (!auth.device) return; // cancelled while the request was in flight
    if (result.status === 'pending') {
      $('auth-status').textContent = 'Esperando autorización…';
      return;
    }
    if (result.status === 'slow_down') {
      $('auth-status').textContent = 'El proveedor pidió esperar un poco más…';
      return;
    }
    authStop();
    if (result.status === 'success') {
      $('auth-pending').classList.add('hidden');
      $('auth-linked').classList.remove('hidden');
      $('auth-account').textContent = `Vinculado como ${result.account}`;
      $('btn-auth-start').classList.remove('hidden');
      $('btn-auth-start').textContent = 'Revincular cuenta';
      toast(`Cuenta vinculada: ${result.account}`, 'success');
      await refreshAppInfo();
      return;
    }
    $('auth-pending').classList.add('hidden');
    authShowIdle(state.settingsView);
    toast(
      result.status === 'denied'
        ? 'Autorización rechazada en el navegador'
        : 'El código expiró; vuelve a intentarlo',
      'error',
    );
  } catch (error) {
    $('auth-status').textContent = `Error de red: ${error.message}`;
  }
}

async function authStart() {
  const provider = $('set-provider').value;
  authStop();
  const button = $('btn-auth-start');
  button.disabled = true;
  try {
    const device = await call('auth_start', { provider });
    authShowCode(device, provider);
    await authPollTick();
  } catch (error) {
    authStop();
    authShowIdle(state.settingsView);
    toast(`No se pudo iniciar la vinculación: ${error.message}`, 'error');
  } finally {
    button.disabled = false;
  }
}

// ──────────────────────────────── wiring ─────────────────────────────────

function switchView(view) {
  if (state.view === view) return;
  state.view = view;
  render();
}

$('nav').addEventListener('click', (event) => {
  const item = event.target.closest('.nav-item');
  if (item) switchView(item.dataset.view);
});

function closeSettings() {
  authStop();
  $('settings-modal').classList.add('hidden');
}

$('btn-settings').addEventListener('click', openSettings);
$('btn-settings-close').addEventListener('click', closeSettings);
$('settings-form').addEventListener('submit', saveSettings);
// No button: the key is validated as soon as it is pasted or typed.
$('set-tmdb')?.addEventListener('input', scheduleTmdbValidation);
$('set-tmdb')?.addEventListener('paste', () => setTimeout(scheduleTmdbValidation, 0));
$('set-tmdb')?.addEventListener('blur', () => {
  if ($('set-tmdb').value.trim()) validateTmdbKey(null);
});
$('btn-auth-start').addEventListener('click', authStart);
$('btn-auth-cancel').addEventListener('click', () => {
  authStop();
  $('auth-pending').classList.add('hidden');
  authShowIdle(state.settingsView);
});
$('set-provider').addEventListener('change', () => {
  authStop();
  authShowIdle(state.settingsView);
});
$('set-slots').addEventListener('input', (event) => {
  $('set-slots-value').textContent = event.target.value;
});
$('settings-modal').addEventListener('click', (event) => {
  if (event.target === $('settings-modal')) closeSettings();
});

$('btn-sync').addEventListener('click', async () => {
  if (state.busy.sync) return;
  state.busy.sync = true;
  const button = $('btn-sync');
  button.disabled = true;
  button.textContent = 'Sincronizando…';
  try {
    const result = await call('refresh_now');
    toast(`Sincronizado con el debrid (${result.changed} cambios)`, 'success');
    await refreshTransfers();
  } catch (error) {
    toast(`No se pudo sincronizar: ${error.message}`, 'error');
  } finally {
    state.busy.sync = false;
    button.disabled = false;
    button.textContent = 'Sincronizar';
  }
});

$('service-select').addEventListener('change', async (event) => {
  const provider = event.target.value;
  try {
    const view = await loadSettings();
    await call('save_settings', {
      payload: {
        settings: { ...view.settings, provider },
        torbox_token: null,
        realdebrid_token: null,
        tmdb_key: null,
      },
    });
    await refreshAppInfo();
    render();
    toast(`Servicio activo: ${provider === 'torbox' ? 'TorBox' : 'Real-Debrid'}`, 'success');
  } catch (error) {
    toast(`No se pudo cambiar el servicio: ${error.message}`, 'error');
  }
});

$('magnet-bar').addEventListener('submit', async (event) => {
  event.preventDefault();
  const input = $('magnet-input');
  const magnet = input.value.trim();
  if (!magnet || state.busy.magnet) return;
  if (!magnet.startsWith('magnet:')) {
    toast('Solo se admiten enlaces magnet en esta versión', 'error');
    return;
  }
  state.busy.magnet = true;
  const button = $('btn-add-magnet');
  button.disabled = true;
  button.textContent = 'Agregando…';
  try {
    const outcome = await call('add_magnet', { magnet, kind: '', season: null, episode: null });
    input.value = '';
    toast(addToastMessage(outcome), outcome.queued || outcome.duplicate ? 'warn' : 'success');
    await refreshTransfers();
  } catch (error) {
    toast(`No se pudo añadir: ${error.message}`, 'error');
  } finally {
    state.busy.magnet = false;
    button.disabled = false;
    button.textContent = 'Agregar enlace';
  }
});

document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape') {
    $('settings-modal').classList.add('hidden');
    return;
  }
  if (!event.ctrlKey) return;
  const map = { '1': 'search', '2': 'downloads', '3': 'discover', '4': 'logs' };
  const view = map[event.key];
  if (view) {
    event.preventDefault();
    switchView(view);
  }
});

// ──────────────────────────────── bootstrap ──────────────────────────────

async function boot() {
  log('TorDownloader PRO (Tauri) iniciado');
  try {
    await refreshAppInfo();
    await loadSettings();
    await refreshTransfers();
    try {
      state.comet = await call('comet_status');
      log(`Comet: ${state.comet.name} v${state.comet.version} (manifiesto configurado)`, 'success');
    } catch (error) {
      log(`Comet no disponible: ${error.message}`, 'warn');
    }
    if (state.preview) {
      log('MODO VISTA PREVIA: datos de ejemplo (solo depuración)', 'warn');
      state.transfers = previewTransfers();
      state.results = previewResults();
      state.tmdbResults = previewTmdb();
    }
    render();
    refreshCloudflarePending();
    if (state.appInfo.open_settings) openSettings();
    // The queue only advances when the provider is polled, so the periodic tick
    // refreshes the debrid too (previously it only re-read the local table, and
    // transfers stayed at "pending" until the user pressed Sincronizar).
    setInterval(async () => {
      if (state.preview) return;
      try {
        await call('refresh_now');
      } catch (error) {
        log(`Sincronización con el debrid: ${error.message}`, 'warn');
      }
      await refreshTransfers();
    }, 8000);
    // Follow the user-driven Cloudflare window so the banner appears/disappears
    // with it (see `src-tauri/src/cloudflare.rs`).
    setInterval(refreshCloudflarePending, 2000);
  } catch (error) {
    toast(`No se pudo iniciar: ${error.message}`, 'error');
    render();
  }
}

// Sample rows for visual verification only (enabled by TDP_UI_PREVIEW in a
// debug build); never reachable in a normal run.
function previewTransfers() {
  const base = {
    provider: 'torbox',
    provider_label: 'TorBox',
    kind: 'series',
    season: 3,
    dest_folder: 'La casa del dragón (2022)/Season 03',
    created_at: '2026-11-11 08:00:00',
  };
  return [
    { ...base, id: 1, name: 'House.of.the.Dragon.S03E02.1080p.WEB-DL.DDP5.1.x264-NTb', episode: 2, status: 'downloading', bytes_total: 3221225472, bytes_done: 1395586048, error: null, file_name: 'House.of.the.Dragon.S03E02.mkv' },
    { ...base, id: 2, name: 'House.of.the.Dragon.S03E03.1080p.WEB-DL', episode: 3, status: 'queued', bytes_total: 2906546176, bytes_done: 0, error: null, file_name: null },
    { ...base, id: 3, name: 'House.of.the.Dragon.S03E04.1080p.WEB-DL', episode: 4, status: 'failed', bytes_total: 2906546176, bytes_done: 0, error: 'El CDN respondió 404 — el enlace caducó. Pulsa Reintentar para pedir uno nuevo.', file_name: null },
    { ...base, id: 4, name: 'House.of.the.Dragon.S03E01.1080p.WEB-DL', episode: 1, status: 'done', bytes_total: 3221225472, bytes_done: 3221225472, error: null, file_name: 'House.of.the.Dragon.S03E01.mkv' },
  ];
}

function previewResults() {
  const rows = [
    ['La casa del dragón T3E2 1080p Latino', 1395586048, 42, 12, 'Torrentio'],
    ['House.of.the.Dragon.S03E02.1080p.WEB-DL.DDP5.1', 3221225472, 18, 4, 'Torrentio'],
    ['La casa del dragón T3E2 720p Castellano', 1073741824, 9, 2, 'Torrentio'],
    ['House of the Dragon S03E02 2160p HDR', 8589934592, 3, 1, 'Cometa'],
    ['La casa del dragón T3E2 1080p Dual', 2147483648, 1, 0, 'Cometa'],
  ];
  return rows.map(([title, size, seeders, peers, indexer]) => ({
    title,
    size_bytes: size,
    seeders,
    peers,
    indexer,
    magnet: `magnet:?xt=urn:btih:${'a'.repeat(40)}`,
    info_hash: 'a'.repeat(40),
    link: null,
  }));
}

function previewTmdb() {
  return [
    { title: 'La casa del dragón', year: 2022, rating: 8.4, poster: null, overview: '' },
    { title: 'Andor', year: 2022, rating: 8.2, poster: null, overview: '' },
    { title: 'The Last of Us', year: 2023, rating: 8.6, poster: null, overview: '' },
    { title: 'Severance', year: 2022, rating: 8.7, poster: null, overview: '' },
    { title: 'Foundation', year: 2021, rating: 7.8, poster: null, overview: '' },
    { title: 'Silo', year: 2023, rating: 8.1, poster: null, overview: '' },
    { title: 'Shogun', year: 2024, rating: 8.5, poster: null, overview: '' },
    { title: 'Dark', year: 2017, rating: 8.4, poster: null, overview: '' },
  ];
}

boot();


