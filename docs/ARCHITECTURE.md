# Arquitectura

## Capas

```
┌────────────────────────────────────────────────────────────┐
│ ui/ (HTML/CSS/JS, WebView2) — sólo dibuja y emite comandos │
└───────────────────────────┬────────────────────────────────┘
                            │ #[tauri::command] (acciones)
                            │ eventos Tauri     (resultados)
┌───────────────────────────▼────────────────────────────────┐
│ src-tauri/src/main.rs     — puente IPC (DTOs, sin dominio) │
└───────────────────────────┬────────────────────────────────┘
                            │
┌───────────────────────────▼────────────────────────────────┐
│ app::AppService   — orquesta: add → refresh → enqueue →    │
│                     finalize (rename + subtítulos + DB)    │
└───┬──────────┬──────────┬──────────┬──────────┬────────────┘
    │          │          │          │          │
 layout    downloader   worker    debrid      db / cache / secrets / tmdb /
 (puro)    (HTTP/Range) (cola)    (TorBox/RD) sources / subtitles / parse
```

Dependencias prohibidas (verificadas por revisión de imports):
el shell Tauri **no** contiene lógica de dominio; `layout` es puro (sin E/S ni red);
`db` no importa `tauri`.

## Concurrencia

| Elemento | Modelo |
|---|---|
| Runtime | `tokio` multi-thread (4 workers) |
| Cola de descargas | **actor único**: el estado vive en una tarea; comandos por `mpsc`, resultados por `mpsc` interno, observadores por `broadcast` |
| Ranuras | `max_concurrent_downloads` (por defecto **3**), FIFO |
| Reintentos | por trabajo: `attempt` con backoff `attempt * 2 s`, máx. 3 |
| SQLite | `DbHandle` → `spawn_blocking` + mutex **sin** atravesar `.await` |
| Cancelación | `CancelFlag` (`AtomicBool`) por trabajo |

El actor sólo llama a `dispatch()` cuando hay hueco libre; nunca se bloquea
esperando una descarga (las descargas son tareas hijas que notifican por canal).

## Flujo de una descarga

1. `add` → validación de token → `POST` de debrid → fila en `transfers`
   (`status = pending`) con clave única `(provider, info_hash)`; los duplicados
   actualizan la fila existente (re-ejecución idempotente).
2. `refresh` → `list_torrents` del proveedor → normaliza estado
   (`completed | cached | finished | downloaded` = listo) → actualiza la fila.
3. Si el torrent está listo → se resuelve el enlace CDN
   (TorBox `requestdl`, Real-Debrid `unrestrict/link`) → se elige el archivo del
   episodio pedido (o el mayor) → se calcula el destino Jellyfin → `queue.add`.
4. El actor descarga con `Range` si hay `.part`, verifica tamaño, y renombra
   `.part` → destino final **sólo** si está completo.
5. El bucle de eventos ve `Completed` → renombra a `Título.SxxEyy.ext`, mueve
   subtítulos, (opcional) descarga subtítulo, `status = done`.

## Esquema SQLite

Migraciones forward-only con `PRAGMA user_version` (v1 actual):

```sql
settings(id=1, destination_folder, movies_folder, series_folder,
         auto_remove_completed, max_concurrent_downloads, subtitles_enabled,
         subtitle_languages, provider, theme_dark, updated_at)

transfers(id, provider, info_hash, torrent_id, name, kind, season, episode,
          status, bytes_total, bytes_done, error, dest_root, dest_folder,
          file_name, created_at, updated_at,
          UNIQUE(provider, info_hash))
  idx_transfers_status(status)
  idx_transfers_episode(name, season, episode)
```

`status`: `pending | queued | downloading | failed | done | cancelled`.
Los secretos **no** están en la base de datos.

## Decisiones y sus motivos

| Decisión | Motivo |
|---|---|
| Tauri 2 (WebView2) en lugar de Electron | dominio 100 % Rust con frontend HTML/CSS/JS estático: sin Node, sin npm ni bundler (lo que se quería dejar atrás) |
| CDN allowlist inyectable | el original tenía la lista fija; aquí es un objeto (`CdnAllowlist`) para poder probar el motor contra un servidor local **sin** debilitar producción (producción exige HTTPS + host de debrid) |
| Descarga a `<dest>.part` | reanudable y atómica: nunca queda un archivo final a medias; el original escribía directamente sobre el destino |
| Un trabajo por transferencia | el original encolaba por archivo; aquí se elige el archivo del episodio y se encola uno, lo que mantiene la cola simple y el estado 1:1 con la fila |
| Búsqueda por addons Stremio (Comet + Torrentio) | el original lanzaba procesos Python que scrapeaban webs; aquí se consultan dos addons JSON que devuelven info hashes para el debrid (sin subprocesos) |
| Subtítulos por HTTPS directo | mismo endpoint que usaba `subtitles.py`, sin proceso hijo |
| Secretos en Credential Manager | requisito de seguridad: la DB y los logs no contienen tokens |
