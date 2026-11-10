# TorDownloader PRO — versión Rust

Cliente de debrid (TorBox / Real-Debrid) escrito **íntegramente en Rust**: un solo
`.exe`, sin Electron, sin Node, sin `npm`, sin scripts Python auxiliares.

Descarga torrents vía debrid y los deja en una biblioteca con estructura Jellyfin:

```
película -> <carpeta de películas>/<Título (Año)>/
serie    -> <carpeta de series>/<Título (Año)>/Season NN/
```

Los archivos se renombran a `Título.SxxEyy.ext` (series) y los subtítulos se mueven
junto a su vídeo (`Título.SxxEyy.spa.srt`).

---

## Estado del proyecto

Esta es una reimplementación funcional del cliente Electron original
(`F:\PyApps\tordownloaderElectron`, v1.0.24). El motor (descargas, reanudación,
cola de 3 ranuras, base de datos, disposición Jellyfin, clientes de debrid) está
portado y **verificado con tests**, incluido un servidor HTTP local real para
probar la reanudación. La cobertura de interfaz es deliberadamente más pequeña que
la del original: consulta [`docs/PARITY.md`](docs/PARITY.md) para la matriz exacta
de qué está portado y qué no.

Motivo del rewrite: el árbol de dependencias de Electron/npm acumuló
vulnerabilidades (cadena `electron-builder` → `app-builder-lib` → `minimatch`,
`tar`, `glob`) y un ciclo de `npm audit fix --force`. Aquí no hay ecosistema npm:
las dependencias son crates de Rust, auditables con `cargo deny` / `cargo audit`.

## Interfaz

![Transferencias](docs/design/screen-transfers.png)

Sistema de diseño propio implementado en Rust (sin CSS ni webview): barra lateral
de navegación con iconos pintados, panel de resumen tipo instrumento, tarjetas de
transferencia con progreso y estados semánticos, tabla de resultados con columnas
numéricas alineadas, y tipografía del sistema (Segoe UI + Cascadia Mono).

| Buscar | Ajustes |
|---|---|
| ![Buscar](docs/design/screen-search.png) | ![Ajustes](docs/design/screen-settings.png) |

Tokens, componentes, estados y el flujo de verificación visual están en
[`docs/design/README.md`](docs/design/README.md); la especificación completa en
[`docs/design/UI-SPEC.md`](docs/design/UI-SPEC.md).

Atajos de teclado: `Ctrl+1` … `Ctrl+4` cambian de pestaña.

## Requisitos

| Herramienta | Versión | Notas |
|---|---|---|
| Rust (MSVC) | 1.85+ (probado con 1.93) | `rustup default stable-x86_64-pc-windows-msvc` |
| Visual Studio Build Tools | C++ workload | requerido por MSVC y por `rusqlite` (SQLite embebido) |
| Windows | 10/11 x64 | único objetivo soportado |

No hace falta Node, Python, SQLite ni ninguna DLL adicional: SQLite se compila
dentro del binario (`rusqlite` con `bundled`).

## Compilar

```powershell
cd F:\PyApps\tordownloaderRust
cargo build --release
```

El ejecutable queda en `target\release\tordownloader-pro.exe`.

> **Proxy**: en esta máquina el índice de crates.io sólo responde por IPv4. Si
> `cargo build` falla con `Could not connect to server`, arranca el proxy local
> `start.ps1` (o exporta `HTTPS_PROXY`) — ver §Solución de problemas.

## Ejecutar

```powershell
# con el lanzador: comprueba/compila y abre la app
.\start.ps1

# o directamente
.\target\release\tordownloader-pro.exe
```

Datos de usuario: `%APPDATA%\tordownloader-pro\`

| Archivo | Contenido |
|---|---|
| `tordownloader.db` | ajustes no secretos + historial de transferencias (SQLite WAL) |
| Credenciales | **no** están aquí: van al Administrador de credenciales de Windows |

## Configuración (Ajustes dentro de la app)

1. **Carpeta de series** / **Carpeta de películas** (o una carpeta genérica).
2. **Servicio** de debrid y su token:
   - TorBox → token de API.
   - Real-Debrid → token de API.
   Los tokens se guardan cifrados por Windows, nunca en la base de datos ni en logs.
3. **Clave TMDB** (metadatos en español: título/año canónicos de la carpeta).
4. **URL + clave de Jackett/Prowlarr** para la pestaña Buscar
   (p. ej. `http://127.0.0.1:9117`).
5. Descargas simultáneas (1–8, por defecto **3**), subtítulos e idioma.

## Verificar

```powershell
cargo test            # 108 tests: 99 unitarios + 9 de integración con servidor HTTP real
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

Los tests de integración levantan un servidor HTTP en `127.0.0.1:0` y comprueban el
motor de descargas contra sockets reales: `206` con `Range`, `416` al reanudar,
servidores que ignoran `Range`, streams truncados, `404`, cancelación y progreso
monótono.

## Arquitectura

```
ui (egui)  ->  app (orquestación)  ->  core
              ui/theme + ui/widgets (sistema de diseño, sin CSS)
                                       ├─ layout      (Jellyfin, regexes del parser)
                                       ├─ downloader  (Range/resume/truncado/CDN)
                                       ├─ worker      (cola N ranuras, reintentos)
                                       ├─ debrid      (torbox, realdebrid)
                                       ├─ db          (SQLite, migraciones)
                                       ├─ tmdb        (metadatos es-ES)
                                       ├─ metasearch  (Jackett/Prowlarr JSON)
                                       ├─ subtitles   (OpenSubtitles-v3 + sidecars)
                                       ├─ cache       (caché de sesión)
                                       └─ secrets     (Windows Credential Manager)
```

Reglas clave: la UI nunca hace E/S (todo se ejecuta en el runtime `tokio`);
SQLite y el sistema de archivos van en `spawn_blocking`; `#![forbid(unsafe_code)]`.

Detalles en [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) y seguridad en
[`docs/SECURITY.md`](docs/SECURITY.md).

## Solución de problemas

| Síntoma | Causa / solución |
|---|---|
| `Could not connect to server` al compilar | crates.io no resuelve IPv4/IPv6 aquí. Arranca el proxy: `node "$env:TEMP\cargo-ipv4-proxy.js"` y compila con `HTTPS_PROXY=http://127.0.0.1:8877` (lo hace `start.ps1 -Proxy`). |
| `link.exe not found` | falta el workload C++ de Visual Studio Build Tools. |
| La app abre sin fuentes/idioma raro | el binario embebe las fuentes; si ves cuadros, reporta la versión de Windows. |
| "no hay token de TorBox configurado" | Ajustes → pega el token y pulsa «Guardar ajustes». |

## Licencia

MIT.
