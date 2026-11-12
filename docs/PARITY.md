# Matriz de paridad (Electron 1.0.24 → Rust)

Leyenda: **✅ portado y verificado** · **🟡 portado, verificación parcial** ·
**❌ no portado** (con motivo).

## Motor y datos

| Capacidad | Estado | Evidencia |
|---|---|---|
| Parser de nombres de release (título/año/temporada/episodio) | ✅ | `layout::parse_release_name`, 10 tests (incluye `1923`, `1883`, `T2E1`, grupo, año entre paréntesis) |
| Disposición Jellyfin (`<Título (Año)>/Season NN`) | ✅ | `layout::compute_destination_with_meta` + tests (override de temporada, `S01` suelto, fallback, error sin carpeta) |
| Saneado de segmentos (incluye reservados Windows y longitud) | ✅ | `layout::safe_segment` + tests |
| Renombrado `Título.SxxEyy.ext` | ✅ | `layout::rename_template` + tests |
| Mover subtítulos junto al vídeo | ✅ | `subtitles::move_sidecars` + test con 2 idiomas y archivo ajeno intacto |
| Motor de descarga con `Range` (206/416/RangeIgnored) | ✅ | `downloader::Downloader` + 9 tests **contra servidor HTTP real** |
| Truncado = fallo (nunca éxito silencioso) | ✅ | test `truncated_stream_fails_and_keeps_partial_for_resume` |
| Cola 3 ranuras FIFO, reintentos, cancelación | ✅ | `worker` + 5 tests (límite de ranuras, FIFO, progreso, cancelación, reintentos) |
| SQLite + migraciones `user_version` | ✅ | `db` + tests (idempotencia, ajustes, upsert por hash, patch, limpieza) |
| Caché de resolución de temporada (sólo sesión) | ✅ | `cache::SessionCache` + tests (TTL, evicción, limpieza) |
| Detección de episodios ya descargados (disco + cola, con tokens del título) | ✅ | `app::scan_episodes_on_disk` + 2 tests (incluye el falso positivo tipo *Lanterns*) |
| Cliente TorBox (add/list/info/requestdl/delete/user/auth) | 🟡 | contrato y parsing con tests unitarios; sin prueba contra la API real (requiere token) |
| Cliente Real-Debrid (OAuth device, add/list/info/selectFiles/unrestrict/delete/user) | 🟡 | idem |
| TMDB (resolve es-ES, validate, temporada, external_ids→IMDb) | 🟡 | parsing con tests; sin clave real en CI |
| Búsqueda en addons Stremio (Comet + Torrentio) | ✅ | `sources` + `comet` + `torrentio`, con tests de parseo y fixtures reales — **sustituye** al runner Python y a Jackett/Prowlarr |
| Subtítulos (OpenSubtitles-v3 + validación + escritura atómica) | 🟡 | validación/HTML/nombres con tests; la descarga real depende de red externa |

## Interfaz

| Capacidad | Estado |
|---|---|
| Ventana nativa, tema oscuro, pestañas | ✅ |
| Transferencias: estado, barra de progreso, error, reintentar/cancelar/quitar | ✅ |
| Buscar: consulta, tipo, temporada/episodio, tabla de resultados, añadir | ✅ |
| Ajustes: carpetas, servicio, vinculación de cuenta, TMDB, ranuras, subtítulos | ✅ |
| Registro de actividad (500 líneas) | ✅ |
| Flujo de dispositivo (device-code) con botón «Vincular» | ❌ clientes implementados (`auth_start`/`auth_poll`), falta el modal |
| Selector por episodio con desplegable de archivos candidatos | ❌ sustituido por búsqueda + añadir (la elección de archivo dentro del torrent sí existe: `app::choose_file`) |
| Sección Biblioteca (borrar títulos), Calendario, Descubrir/Catálogo | ❌ |
| Auto-updater (NSIS/`electron-updater`) | ❌ fuera de alcance de un binario suelto |
| FlareSolverr / puente Cloudflare / actualizador de plugins | ❌ no aplica: sin scraping |
| Servidor web (`build:server`) | ❌ |

## Diferencias deliberadas (mejoras)

1. **Secretos** en el Administrador de credenciales de Windows (el original los
   guardaba en SQLite en claro).
2. **Escritura atómica** (`.part` → rename) y saneado de nombres reservados de
   Windows; el original no los trataba.
3. **Un solo cliente HTTP** con timeouts, pooling y reintentos acotados con
   backoff; el original creaba `axios` por llamada (`axios({...})`).
4. **Sin procesos hijos**: nada de `python`, `subtitles.exe` ni scraping.
5. **Sin P2P**: allowlist de CDN verificada por tests (el original ya era
   debrid-only, ahora está probado).
