# Seguridad

Este rewrite existe, en parte, para salir del lío de vulnerabilidades del árbol
npm. Por eso la seguridad se trata como requisito, no como extra.

## Credenciales

| Qué | Dónde |
|---|---|
| Tokens TorBox / Real-Debrid (Token Auth) y clave TMDB | **Windows Credential Manager** (crate `keyring`, servicio `tordownloader-pro`), nunca en SQLite |
| Base de datos | `%APPDATA%\tordownloader-pro\tordownloader.db` — sólo configuración no secreta |

- Nada de tokens en `Debug`/`Display`: los errores usan `secrets::redact()` (sólo
  longitud) y `secrets::redact_url()` (oculta usuario/contraseña y valores de
  query tipo `token`, `key`, `sig`, `auth`, `password`).
- `redact` está cubierto por tests que comprueban que **no** se filtra ningún
  carácter del secreto.

## Salida de red

- **Sólo HTTPS**: `CdnAllowlist::production()` exige `https` y host de debrid
  (`dl.torbox.app`, `cdn.torbox.app`, `torbox.app`, `media.torbox.app`,
  `tb-cdn.io`, `tb-cdn.cx`, `real-debrid.com`, `rd.nu` y sus subdominios).
- Un enlace que no sea de esos dominios se rechaza con
  `AppError::UnsafeUrl` **antes** de tocar el disco. Hay tests para: dominio
  ajeno, `http://` en claro, `magnet:`, `file://`, URL inválida y truco de
  sufijo (`torbox.app.evil.com`).
- La app **nunca** descarga por P2P/torrent: sólo debrid.

## Sistema de archivos

- Nombres provenientes del proveedor/torrent se tratan como hostiles:
  - se eliminan separadores y caracteres ilegales (`<>:"/\|?*` y control);
  - se recortan puntos/espacios finales y puntos iniciales;
  - se neutralizan nombres reservados de Windows (`CON`, `PRN`, `AUX`, `NUL`,
    `COM1..9`, `LPT1..9`, también con extensión: `CON.mkv` → `_CON.mkv`);
  - se limita cada segmento a 120 caracteres.
- El destino se compone siempre a partir de una raíz configurada + segmentos
  saneados; no se aceptan rutas absolutas ni `..` provenientes del torrent.
- Escritura atómica: se descarga a `<destino>.part`, se hace `sync_all` y sólo
  entonces se renombra al nombre final (nunca queda un archivo a medias). Los
  subtítulos usan el mismo patrón (`<archivo>.part` → rename).

## Código

- `#![forbid(unsafe_code)]` en el binario.
- Sin `Command`/shell: no se ejecuta ningún proceso externo (el original lanzaba
  Python).
- Sin `unwrap()`/`expect()` en rutas de red/disco/DB. Los únicos `expect` están en
  la construcción de expresiones regulares **estáticas** (constantes literales),
  donde un fallo es un error de programación detectado en el primer test.

## Dependencias

- Árbol de crates, no de paquetes npm. Para auditar:

```powershell
cargo install cargo-audit cargo-deny   # una vez (requiere red)
cargo audit
cargo deny check advisories bans licenses sources
```

- Política: sin dependencias `git`, sin features innecesarias, y las que se usan
  están declaradas explícitamente en `Cargo.toml`.
- `rusqlite` usa `bundled`: SQLite viaja compilado, sin DLL del sistema que pueda
  quedar desactualizada.

## Qué NO hace esta versión (y por tanto no hay que temer)

- No se conecta a Trackers, no hace seeding, no abre puertos.
- No llama a APIs de actualización ni descarga ejecutables.
- No lee cookies de navegador ni lanza FlareSolverr.
