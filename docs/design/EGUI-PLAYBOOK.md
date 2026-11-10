# egui / eframe 0.35 — implementation playbook
All signatures read from the installed `egui-0.35.0`, `eframe-0.35.0`, `epaint-0.35.0` sources under `C:\Users\ferna\.cargo\registry\src\index.crates.io-*` (crate-relative paths cited); this app's `src/ui/` module (`mod.rs`, `theme.rs`, `fonts.rs`, `widgets.rs`) implements this shape in §0.
## 0. `eframe::App` (verified)
```rust
pub trait App { // eframe-0.35.0/src/epi.rs:152
    fn logic(&mut self, ctx: &egui::Context, frame: &mut Frame) {}  // before ui(); NO painting
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame);         // REQUIRED; gets the root Ui
    fn save(&mut self, _storage: &mut dyn Storage) {}
    fn auto_save_interval(&self) -> std::time::Duration { /* 30 s */ }
} // also: clear_color(..) -> [f32; 4], persist_egui_memory() -> bool, raw_input_hook(..)
```
There is no `App::update` in 0.35. The root `Ui` has no margin/background (`epi.rs:167`); add `egui::Panel`s in order, then a `CentralPanel` **last** (`containers/panel.rs:1-15`).
## 1. Full dark theme
`Visuals` (`style.rs:985`): `panel_fill, window_fill, extreme_bg_color, faint_bg_color, override_text_color: Option<Color32>, hyperlink_color, striped` (+ `dark_mode, widgets, selection, text_edit_bg_color, code_bg_color, window_stroke, window_corner_radius, menu_corner_radius, window_shadow, popup_shadow, button_frame, indent_has_left_vline, interact_cursor`).
`Widgets` = `noninteractive/inactive/hovered/active/open`, each `WidgetVisuals { bg_fill, weak_bg_fill, bg_stroke, fg_stroke, corner_radius, expansion }` (`:1284`); `Selection { bg_fill, stroke }` (`:1188`); `Spacing` (`:384`): `item_spacing: Vec2, window_margin: Margin, button_padding: Vec2, interact_size: Vec2, indent: f32, text_edit_width: f32` (+ `menu_margin, slider_width, combo_width, icon_width, icon_spacing, scroll`).
```rust
fn apply_theme(ctx: &egui::Context) {
    use egui::style::WidgetVisuals;
    use egui::{Color32, CornerRadius, Margin, Stroke, Visuals};
    ctx.set_theme(egui::Theme::Dark); // context.rs:2102 — pin dark even if the OS says Light
    ctx.all_styles_mut(|style| {     // :2145 — mutates BOTH dark_style and light_style
        let mut v = Visuals::dark();
        v.panel_fill = Color32::from_rgb(0x0F, 0x11, 0x15); v.window_fill = Color32::from_rgb(0x16, 0x19, 0x1F);
        v.extreme_bg_color = Color32::from_rgb(0x0A, 0x0C, 0x0F); // TextEdits, scroll bars
        v.faint_bg_color = Color32::from_rgb(0x1A, 0x1E, 0x25);   // striped Grid rows
        v.window_stroke = Stroke::new(1.0, Color32::from_rgb(0x2A, 0x30, 0x3A)); v.window_corner_radius = CornerRadius::same(10);
        v.override_text_color = Some(Color32::from_rgb(0xE6, 0xE9, 0xEF)); v.striped = true;
        v.hyperlink_color = Color32::from_rgb(0x6E, 0xA8, 0xFF); v.selection.bg_fill = Color32::from_rgb(0x2D, 0x5C, 0xC8).gamma_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(0xA8, 0xC8, 0xFF));
        let line = Color32::from_rgb(0x30, 0x36, 0x40);
        let wv = |bg, fg, edge: Color32, cr: u8| WidgetVisuals { bg_fill: bg, weak_bg_fill: bg,
            bg_stroke: Stroke::new(1.0, edge), fg_stroke: Stroke::new(1.0, fg), corner_radius: CornerRadius::same(cr), expansion: 0.0 };
        v.widgets.noninteractive = wv(Color32::from_rgb(0x16, 0x19, 0x1F), Color32::from_rgb(0xB4, 0xBC, 0xC8), line, 6);
        v.widgets.inactive = wv(Color32::from_rgb(0x1E, 0x23, 0x2B), Color32::from_rgb(0xD8, 0xDE, 0xE8), line, 8);
        v.widgets.hovered = wv(Color32::from_rgb(0x26, 0x2C, 0x36), Color32::from_rgb(0xF2, 0xF5, 0xFA), Color32::from_rgb(0x3E, 0x46, 0x54), 8);
        v.widgets.active = wv(Color32::from_rgb(0x2D, 0x5C, 0xC8), Color32::WHITE, Color32::from_rgb(0x5B, 0x86, 0xE8), 8);
        v.widgets.open = wv(Color32::from_rgb(0x1A, 0x1F, 0x26), Color32::from_rgb(0xE6, 0xE9, 0xEF), line, 8);
        style.visuals = v; style.animation_time = 0.18;
        style.spacing.item_spacing = egui::vec2(8.0, 6.0); style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size = egui::vec2(44.0, 26.0); style.spacing.text_edit_width = 320.0;
        style.spacing.indent = 16.0; style.spacing.window_margin = Margin::same(10); // Margin: i8
    });
}
```
`set_visuals(v)` == `style_mut_of(self.theme(), |s| s.visuals = v)` (`context.rs:2212`) — current theme only; for a UI toggle use `set_theme(theme)` + `style_mut_of(theme, …)`.
## 2. Typography + runtime system fonts
`TextStyle` (`style.rs:71`): `Small, Body, Monospace, Button, Heading, Name(Arc<str>)`; `Style::text_styles: BTreeMap<TextStyle, FontId>` (`:288`); `FontId::new(size, family)` / `::proportional` / `::monospace` (`epaint/src/text/fonts.rs:27`); defaults Small 9, Body 13, Button 13, Heading 18, Monospace 13.
```rust
style.text_styles = [
    (TextStyle::Small,     FontId::new(10.0, FontFamily::Proportional)),
    (TextStyle::Body,      FontId::new(14.0, FontFamily::Proportional)),
    (TextStyle::Button,    FontId::new(14.0, FontFamily::Proportional)),
    (TextStyle::Heading,   FontId::new(20.0, FontFamily::Proportional)),
    (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    (TextStyle::Name("caption".into()), FontId::new(11.0, FontFamily::Proportional)),
].into(); // BTreeMap<TextStyle, FontId>
```
Windows fonts (verified here: `C:\Windows\Fonts\segoeui.ttf`, `...\CascadiaMono.ttf`): `std::fs::read` suffices — no crate needed (`fontdb` only to enumerate families / `.ttc` faces).
```rust
fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default(); // keeps built-in emoji/fallback families
    let mut add = |file: &str, key: &str, fam: FontFamily| {
        if let Ok(b) = std::fs::read(file) { // font_data: BTreeMap<String, Arc<FontData>> (fonts.rs:441)
            fonts.font_data.insert(key.into(), std::sync::Arc::new(FontData::from_owned(b)));
            fonts.families.get_mut(&fam).unwrap().insert(0, key.into());
        }
    };
    add(r"C:\Windows\Fonts\segoeui.ttf", "segoe", FontFamily::Proportional);
    add(r"C:\Windows\Fonts\CascadiaMono.ttf", "cascadia", FontFamily::Monospace);
    fonts.families.insert(FontFamily::Name("brand".into()), vec!["segoe".into()]); // custom family
    ctx.set_fonts(fonts); // :2038 — replaces ALL fonts; call once in UiApp::new
}
```
`FontData { font: Cow<'static,[u8]>, index: u32, tweak: FontTweak }`; `from_owned(Vec<u8>)`, `from_static(&'static [u8])`, `.tweak(..)`; `.index` picks a face in a `.ttc`. Keep-defaults: `ctx.add_font(egui::epaint::text::FontInsert::new(name, data, families))` + `InsertFontFamily { family, priority: FontPriority::Highest }` (`:2061`; types exist only at `egui::epaint::text`). `RichText` (`widget_text.rs:26`): `.size .color .font .text_style .strong .italics .monospace .underline .strikethrough .background_color .line_height` — not a widget; pass to `ui.label` / `Label::new`.
## 3. Layout: panels take `&mut Ui`
`Panel` (`containers/panel.rs:180`): `Panel::left/right/top/bottom(id: impl Into<Id>)`, `.resizable(bool)`, `.default_size(f32)`, `.min_size(f32)`, `.max_size(f32)`, `.size_range(impl Into<Rangef>)`, `.exact_size(f32)`, `.frame(Frame)`, `.show(&mut Ui, |ui| …)` (`:363`); no other size methods; `top`/`bottom` default non-resizable; default frame `Frame::side_top_panel(style)`.
```rust
// inside App::ui — panels take the root &mut Ui, NOT &Context
egui::Panel::top("header").resizable(false)
    .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(12, 8)))
    .show(ui, |ui| ui.horizontal(|ui| ui.heading("TorDownloader PRO")));
egui::Panel::left("sidebar").default_size(220.0).min_size(180.0).max_size(340.0).resizable(true)
    .show(ui, |ui| { ui.take_available_space(); /* or resizable panels shrink back */ });
egui::Panel::bottom("status").exact_size(26.0).show(ui, |ui| ui.label("Ready"));
egui::CentralPanel::default() // #[derive(Default)] :1038 — MUST be last; fills the remainder
    .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(12))).show(ui, |ui| { /* content */ });
```
## 4. Surfaces: `egui::Frame` cards
Builders (`containers/frame.rs:96,248-311`): `Frame::new()` (const, == `Frame::NONE`), `.fill(Color32)`, `.stroke(impl Into<Stroke>)`, `.corner_radius(impl Into<CornerRadius>)`, `.inner_margin(impl Into<Margin>)`, `.outer_margin(impl Into<Margin>)`, `.shadow(Shadow)`, `.show(&mut Ui, …) -> InnerResponse<R>` (`:404`). Presets: `Frame::group/central_panel/side_top_panel/window(style)`.
```rust
let card = egui::Frame::new()
    .fill(egui::Color32::from_rgb(0x16, 0x19, 0x1F)).stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(0x2A, 0x30, 0x3A)))
    .corner_radius(egui::CornerRadius::same(10))     // u8 corners
    .inner_margin(egui::Margin::symmetric(14, 10))   // i8 units, inside the stroke
    .outer_margin(egui::Margin::symmetric(0, 6))
    .shadow(egui::Shadow { offset: [0, 2], blur: 12, spread: 0, color: egui::Color32::from_black_alpha(90) });
let _inner = card.show(ui, |ui| { ui.label("Card body"); ui.button("Action"); });
// _inner.response.rect = the full frame; it hugs content_ui.min_rect() + margins
```
Content-sized card: no `take_available_space()`/`ScrollArea` inside; `ui.group` is the stock card; `Margin::ZERO / same(i8) / symmetric(i8, i8)`.
## 5. Custom-painted progress bar
Painter (`painter.rs`): `rect_filled(rect, impl Into<CornerRadius>, impl Into<Color32>)` :397; `rect_stroke(.., impl Into<CornerRadius>, impl Into<Stroke>, StrokeKind)` :406; `text(pos, Align2, impl ToString, FontId, Color32) -> Rect` :469; `circle_filled(pos, f32, impl Into<Color32>)` :356; `line_segment([Pos2; 2], impl Into<Stroke>)` :318.
`ui.allocate_exact_size(Vec2, Sense) -> (Rect, Response)` (`ui.rs:1150`), `allocate_response(Vec2, Sense)` :1138, `allocate_rect(Rect, Sense)` :1256.
```rust
fn progress_bar(ui: &mut egui::Ui, fraction: f32, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
    let pct = fraction.clamp(0.0, 1.0);
    let radius = egui::CornerRadius::same(11);
    let (vis, painter) = (ui.visuals(), ui.painter());
    painter.rect_filled(rect, radius, vis.extreme_bg_color); // track
    if pct > 0.0 {
        let w = (rect.width() * pct).max(2.0 * radius.nw as f32).min(rect.width());
        let fill = egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height()));
        painter.rect_filled(fill, radius, vis.selection.bg_fill); // fill
    }
    painter.text(rect.right_center() - egui::vec2(10.0, 0.0), egui::Align2::RIGHT_CENTER, label,
        egui::FontId::proportional(12.0), vis.text_color()); // right-aligned label
    response
}
```
## 6. Interaction, focus, keyboard
`Response` (`response.rs`): `hovered()` :313, `clicked()` :183, `clicked_by(PointerButton)` :196, `secondary_clicked()` :210, `double_clicked()` :236, `dragged/drag_started/drag_stopped`, `changed()`, `has_focus()` :342, `request_focus()` :370, `on_hover_text(impl Into<WidgetText>) -> Self` :707, `on_hover_cursor(CursorIcon) -> Self` :742, `interact(Sense) -> Self` :783, `context_menu(&self, impl FnOnce(&mut Ui)) -> Option<InnerResponse<()>>` :1008.
`Sense` (`sense.rs`): `hover()`, `click()` (implies focusable), `drag()`, `click_and_drag()`, `focusable_noninteractive()`.
```rust
let (rect, resp) = ui.allocate_exact_size(egui::vec2(180.0, 36.0), egui::Sense::click()); // hover+click+focus
if resp.clicked() { } if resp.clicked_by(egui::PointerButton::Primary) { } if resp.secondary_clicked() { }
if resp.has_focus() { // focus ring
    ui.painter().rect_stroke(rect.expand(2.0), egui::CornerRadius::same(8), ui.visuals().selection.stroke, egui::StrokeKind::Outside);
}
let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("tooltip");
let _ = resp.context_menu(|ui| { if ui.button("Copy").clicked() { ui.close(); } });
if ui.input(|i| i.key_pressed(egui::Key::Escape)) { } // Ui derefs to Context (ui.rs:91)
let _save = ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S)); // :719
```
`Context::input` closures must not call other `ctx` methods inside (deadlock, `context.rs:925`); `consume_key(&mut self, Modifiers, Key) -> bool`.
## 7. Animation
`Context::animate_value_with_time(&self, id: Id, target_value: f32, animation_time: f32) -> f32` (`context.rs:3162`); `animate_bool_with_time(Id, bool, f32) -> f32` :3112; `animate_bool` uses `Style::animation_time`. egui calls `request_repaint()` itself while value != target (:3171) — call the function every frame or the animation stalls.
```rust
let shown = ui.ctx().animate_value_with_time(egui::Id::new("progress-anim"), target, 0.25);
let open  = ui.ctx().animate_bool_with_time(egui::Id::new("header-open"), is_open, 0.18);
ui.ctx().request_repaint_after(std::time::Duration::from_millis(500)); // :1804 explicit timer
```
## 8. Scrolling + dense lists
`ScrollArea` (`containers/scroll_area.rs`): `vertical()` :375, `horizontal()`, `both()`, `auto_shrink(impl Into<Vec2b>)` :605, `max_height(f32)` :432, `max_width(f32)`, `id_salt(impl AsIdSalt)` :482, `stick_to_bottom(bool)` :655, `content_margin(impl Into<Margin>)`, `show(&mut Ui, |ui|) -> ScrollAreaOutput<R>` :960 (use `.inner`), `show_rows(&mut Ui, row_height, total_rows, |ui, Range<usize>|)` :1021.
```rust
egui::ScrollArea::vertical().id_salt("results")
    .auto_shrink([false, false]) // Vec2b: bool or [bool; 2]; false = fill available
    .max_height(ui.available_height()).stick_to_bottom(false) // true for logs
    .show(ui, |ui| { /* rows */ });
egui::ScrollArea::vertical().show_rows(ui, row_h, rows.len(), |ui, range| { // virtualized
    for i in range { ui.label(&rows[i].name); }
});
```
`egui::Grid` (`grid.rs:327`): `.num_columns(usize)`, `.striped(bool)`, `.min_col_width(f32)`, `.min_row_height(f32)`, `.max_col_width(f32)`, `.spacing(impl Into<Vec2>)`, `.show(ui, |ui| { …; ui.end_row(); })` — fine to ~hundreds of rows but lays out every row each frame. For a sticky header + thousands of rows, `egui_extras::TableBuilder` is a **separate crate** matched to the egui version and **not installed here** (absent from Cargo.lock and the registry), so its 0.35 API is unverified; dependency-free alternative: `ScrollArea::show_rows` + hand-painted header.
## 9. Eight traps for 0.2x-era code
1. `App::update` gone → `fn ui(&mut self, ui: &mut Ui, frame: &mut Frame)` (+ optional `logic`); panels take `&mut Ui`, not `&Context`.
2. `TopBottomPanel`/`SidePanel` gone → `egui::Panel::top/bottom/left/right(id)`.
3. `Rounding` gone → `CornerRadius` (u8): `.rounding(8)` → `.corner_radius(CornerRadius::same(8))`; `WidgetVisuals::rounding` → `corner_radius`.
4. `Frame::none()` gone → `Frame::NONE` / `Frame::new()`; `Margin` is `i8` (`Margin::same(8.0)` won't compile; `Frame::inner_margin(8)` works via `From<i8>`).
5. `StrokeKind` now required: `painter.rect_stroke(r, cr, stroke, StrokeKind::Inside)`; `Stroke` is just `{ width, color }` (`Stroke::NONE`), while `egui::epaint::PathStroke` (used by `painter.line`) carries the `kind`.
6. `Context::set_style`/`style_mut` gone → `set_global_style`/`global_style_mut`/`style_mut_of`/`all_styles_mut`; `set_visuals` patches only the current theme.
7. `Sense` literals gone (private fields) → `Sense::click()/hover()/drag()/click_and_drag()/focusable_noninteractive()`; `Sense::click()` implies focus.
8. `FontDefinitions::font_data` values are `Arc<FontData>` (`Arc::new`); `ui.button`/`Button::new` take `impl IntoAtoms` (text or `(image, text)` tuples); `ui.heading` takes `impl Into<RichText>`; `RichText` is not a widget.
## 10. Minimal app skeleton
```rust
use eframe::egui; use egui::{Color32, Margin};
const BG: Color32 = Color32::from_rgb(0x0F, 0x11, 0x15);
struct MyApp { tab: usize, rows: Vec<String> }
impl MyApp { fn new(cc: &eframe::CreationContext<'_>) -> Self {
    install_fonts(&cc.egui_ctx); apply_theme(&cc.egui_ctx); // §2, §1
    Self { tab: 0, rows: vec!["one".into(), "two".into()] }
} }
impl eframe::App for MyApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) { /* I/O only, no UI */ }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let hdr = egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(12, 8));
        egui::Panel::top("header").resizable(false).frame(hdr).show(ui, |ui| {
            ui.horizontal(|ui| { ui.heading("TorDownloader PRO"); ui.label("/  Search"); }); });
        egui::Panel::bottom("status").exact_size(26.0).show(ui, |ui| {
            ui.horizontal(|ui| { ui.label("Ready"); }); });
        egui::Panel::left("sidebar").default_size(220.0).min_size(180.0).max_size(340.0).resizable(true)
            .show(ui, |ui| {
                ui.take_available_space();
                for (i, n) in ["Transfers", "Search", "Settings", "Log"].iter().enumerate() {
                    if ui.selectable_label(self.tab == i, *n).clicked() { self.tab = i; }
                }
            });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(12)))
            .show(ui, |ui| { egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui,
                |ui| for row in &self.rows { ui.label(row); }); });
    }
}
fn main() -> eframe::Result { // eframe::Result<T = ()> = Result<T, Error>
    let options = eframe::NativeOptions { viewport: egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 760.0]), ..Default::default() };
    eframe::run_native("TorDownloader PRO", options, // AppCreator: epi.rs:49
        Box::new(|cc| Ok(Box::new(MyApp::new(cc)) as Box<dyn eframe::App>)))
}
```
The existing `src/main.rs` already matches `run_native` + `AppCreator` exactly.
