# Sistema de diseño (egui 0.35)

La interfaz es **egui/eframe**, no una webview: no hay CSS, HTML ni Node. Todo el
aspecto visual se define en Rust y se pinta con primitivas (`Painter`) o con
widgets de egui estilizados. Este directorio documenta el sistema y cómo
verificarlo visualmente.

## Antes y después

| Antes — egui por defecto | Después — sistema de diseño |
|---|---|
| ![antes](before-legacy-egui.png) | ![después](screen-transfers.png) |

## Dónde vive cada cosa

| Archivo | Responsabilidad |
|---|---|
| [`src/ui/theme.rs`](../../src/ui/theme.rs) | **Tokens**: paleta, escala tipográfica, espaciado, radios, métricas de layout, `apply(ctx)`. Único lugar con colores literales. |
| [`src/ui/widgets.rs`](../../src/ui/widgets.rs) | **Componentes**: tarjeta, píldora de estado con punto, botones (primario/secundario/ghost/peligro), control segmentado, fila de progreso con columnas alineadas, panel de estadísticas, navegación con iconos pintados, estado vacío, banner. |
| [`src/ui/fonts.rs`](../../src/ui/fonts.rs) | Carga **Segoe UI** (regular/semibold/bold) y **Cascadia Mono** desde `C:\Windows\Fonts`; las fuentes de egui quedan como reserva. |
| [`src/ui/mod.rs`](../../src/ui/mod.rs) | *Shell* (barra lateral 232 px, cabecera 56 px, barra de estado 32 px, contenido centrado a 1160) y las cuatro vistas. |
| [`docs/design/UI-SPEC.md`](UI-SPEC.md) | Especificación de diseño (tokens con ratios WCAG, anatomía de componentes, estados, microcopy). |
| [`docs/design/EGUI-PLAYBOOK.md`](EGUI-PLAYBOOK.md) | APIs exactas de egui/eframe 0.35 verificadas contra el código fuente instalado (trampas incluidas). |

Regla: **una vista no puede contener un color literal ni un tamaño mágico**; usa
`theme::*` o un componente de `widgets`.

## Pantallas verificadas

| Transferencias | Buscar |
|---|---|
| ![transferencias](screen-transfers.png) | ![buscar](screen-search.png) |

| Ajustes | Estado vacío |
|---|---|
| ![ajustes](screen-settings.png) | ![vacío](screen-empty.png) |

## Cómo verificarlo visualmente

egui no tiene inspector: se verifica **capturando la ventana real**.

```powershell
# 1) datos de ejemplo (solo compilaciones debug): transferencias y resultados
$env:TDP_UI_PREVIEW = '1'
$env:TDP_UI_TAB = 'transfers'      # transfers | search | settings | log

# 2) abrir la app
.\target\debug\tordownloader-pro.exe

# 3) capturar la ventana (la eleva a topmost y recorta el área de cliente)
.\tools\capture-ui.ps1 -Out .\docs\design\screen-transfers.png
```

`TDP_UI_PREVIEW` y `TDP_UI_TAB` solo existen en compilaciones **debug**
(`#[cfg(debug_assertions)]`): nunca entran en el ejecutable de release ni en el
flujo normal del usuario.

## Decisiones que hacen que parezca un producto

1. **Profundidad sin sombras**: egui no tiene `box-shadow`. La elevación es un
   escalón de tono (`SURFACE` → `ELEVATED`) + borde de 1 px + brillo interior de
   1 px en el borde superior (`top_highlight`). Sin glows.
2. **Un solo acento**: el ámbar se reserva a acción primaria, navegación activa,
   progreso y foco. El ámbar nunca significa "ok" ni "error".
3. **Números que alinean**: toda cifra (tamaño, seeds, %, bytes) va en Cascadia
   Mono, con ancho fijo y alineada a la derecha; es la mayor parte del aspecto
   profesional en interfaces densas.
4. **Panel de instrumentos**: la fila de resumen es **una** tarjeta con cuatro
   celdas separadas por reglas de 1 px, no cuatro tarjetas.
5. **Estados con contrato**: cada acción asíncrona tiene `busy` propio que se
   activa **antes** de lanzar el trabajo y solo se limpia con la respuesta de esa
   acción (nunca en el clic ni por temporizador), así no hay doble envío.
6. **Estados de proceso siempre con palabra**: píldora con punto (relleno u
   hueco) + texto; nunca solo color.
7. **Repintado dirigido por eventos**: `request_repaint_after` solo mientras hay
   trabajo en curso; en reposo la app no consume CPU.

## Skills de diseño y de Rust aplicados

- **Diseño (10)**: `frontend-design`, `high-end-visual-design`,
  `design-taste-frontend`, `minimalist-ui`, `industrial-brutalist-ui`,
  `typography-and-spacing-scale`, `dark-mode-color-systems`, `ui-states`,
  `ui-pattern`, `ui-visual-validator` → destilados en [`UI-SPEC.md`](UI-SPEC.md).
- **Rust/GUI (2)**: `rust-pro`, `rust-async-patterns` (y las normas previas en
  [`docs/standards/`](../standards/)) → reglas de estado, `busy` por acción,
  repintado por eventos, sin E/S en el hilo de UI.
- **Evidencia primaria**: código fuente instalado de `egui`/`eframe`/`epaint`
  0.35 → [`EGUI-PLAYBOOK.md`](EGUI-PLAYBOOK.md).
