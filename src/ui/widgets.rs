//! Reusable components implementing `docs/design/UI-SPEC.md` §3.
//!
//! Every primitive lives here so views stay declarative: no colour literal, no
//! magic spacing number, no ad-hoc widget anywhere else.
//!
//! Immediate-mode contract: custom widgets allocate their rect, paint inside it
//! and return the `Response`, so hover/click/focus stay honest.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Margin, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, vec2,
};

use super::theme;

/// Semantic colour family for pills, banners and accents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
    Info,
}

impl Tone {
    pub fn fg(self) -> Color32 {
        match self {
            Tone::Neutral => theme::TEXT_SECONDARY,
            Tone::Accent => theme::ACCENT,
            Tone::Success => theme::SUCCESS,
            Tone::Warning => theme::WARNING,
            Tone::Danger => theme::DANGER,
            Tone::Info => theme::INFO,
        }
    }

    pub fn bg(self) -> Color32 {
        match self {
            Tone::Neutral => theme::NEUTRAL_TINT,
            Tone::Accent => theme::ACCENT_TINT,
            Tone::Success => theme::SUCCESS_TINT,
            Tone::Warning => theme::WARNING_TINT,
            Tone::Danger => theme::DANGER_TINT,
            Tone::Info => theme::INFO_TINT,
        }
    }

    /// 35 % alpha border derived from the foreground.
    pub fn border(self) -> Color32 {
        self.fg().gamma_multiply(0.35)
    }
}

/// Sidebar icons, painted with primitives (no icon font dependency).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    Transfers,
    Search,
    Settings,
    Log,
}

// ---------------------------------------------------------------------------
// Surfaces
// ---------------------------------------------------------------------------

/// Card: surface fill, hairline border, 8 px radius, 16 px padding, 1 px top
/// highlight (the "material" that replaces a CSS shadow).
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    card_with_padding(ui, 16, add)
}

/// Card with explicit inner padding (16 dense, 20 forms).
pub fn card_with_padding<R>(
    ui: &mut Ui,
    padding: i8,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let response = egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(theme::BORDER, theme::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(padding))
        .show(ui, add);
    top_highlight(ui, response.response.rect);
    response
}

/// 1 px inner highlight on the top edge of a raised surface.
pub fn top_highlight(ui: &Ui, rect: Rect) {
    ui.painter().hline(
        (rect.left() + 1.0)..=(rect.right() - 1.0),
        rect.top() + 0.5,
        Stroke::new(1.0, theme::HIGHLIGHT),
    );
}

// ---------------------------------------------------------------------------
// Typography
// ---------------------------------------------------------------------------

/// Field/group label: 12 px secondary, sentence case (never uppercase).
pub fn label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::font_secondary())
            .color(theme::TEXT_SECONDARY),
    );
}

/// Caption/helper text: 11 px muted.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::font_caption())
            .color(theme::TEXT_MUTED),
    );
}

/// Section title with optional supporting line.
pub fn section_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.label(
        RichText::new(title)
            .font(theme::font_section())
            .color(theme::TEXT),
    );
    if let Some(subtitle) = subtitle {
        ui.label(
            RichText::new(subtitle)
                .font(theme::font_secondary())
                .color(theme::TEXT_MUTED),
        );
    }
}

/// Page title block (title 20 + optional subtitle 12).
pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new(title)
                .font(theme::font_page_title())
                .color(theme::TEXT),
        );
        if let Some(subtitle) = subtitle {
            ui.add_space(theme::SPACE_2);
            ui.label(
                RichText::new(subtitle)
                    .font(theme::font_secondary())
                    .color(theme::TEXT_MUTED),
            );
        }
    });
}

// ---------------------------------------------------------------------------
// Buttons (§3.6)
// ---------------------------------------------------------------------------

/// Primary action: solid amber, dark semibold label. Exactly one per screen.
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    primary_button_enabled(ui, label, true)
}

pub fn primary_button_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    let fill = if enabled {
        theme::ACCENT
    } else {
        theme::BORDER_SUBTLE
    };
    let text_color = if enabled {
        theme::TEXT_ON_ACCENT
    } else {
        theme::TEXT_MUTED
    };
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(
            RichText::new(label)
                .font(theme::font_body())
                .color(text_color),
        )
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(vec2(0.0, theme::BUTTON_HEIGHT)),
    );
    if response.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Secondary action: transparent with a control-identifying outline.
pub fn secondary_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(theme::font_body())
                .color(theme::TEXT),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(theme::BORDER, theme::BORDER_STRONG))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(vec2(0.0, theme::BUTTON_HEIGHT)),
    )
}

/// Ghost action: no fill until hover. Default for row actions.
pub fn ghost_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(theme::font_secondary())
                .color(theme::TEXT_SECONDARY),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(vec2(0.0, theme::BUTTON_HEIGHT_SM)),
    )
}

/// Destructive action, ghost by default (confirm dialogs use a filled variant).
pub fn danger_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(theme::font_secondary())
                .color(theme::DANGER),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(vec2(0.0, theme::BUTTON_HEIGHT_SM)),
    )
}

// ---------------------------------------------------------------------------
// Pills & banners (§3.5, §3.12)
// ---------------------------------------------------------------------------

/// Status pill: tinted background, 6 px dot, label. `hollow` renders an outlined
/// dot so a state is never communicated by colour alone.
pub fn pill(ui: &mut Ui, label: &str, tone: Tone, hollow: bool) -> Response {
    let font = theme::font_secondary();
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, tone.fg());
    let dot = 6.0;
    let gap = theme::SPACE_6;
    let pad_x = 8.0;
    let width = pad_x * 2.0 + dot + gap + galley.size().x;
    let height = theme::PILL_HEIGHT;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS_CONTROL), tone.bg());
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_CONTROL),
        Stroke::new(theme::BORDER, tone.border()),
        StrokeKind::Inside,
    );

    let center = Pos2::new(rect.left() + pad_x + dot / 2.0, rect.center().y);
    if hollow {
        painter.circle_stroke(center, dot / 2.0, Stroke::new(1.0, tone.fg()));
    } else {
        painter.circle_filled(center, dot / 2.0, tone.fg());
    }
    painter.galley(
        Pos2::new(
            center.x + dot / 2.0 + gap,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        tone.fg(),
    );
    response
}

/// Inline banner: tinted strip with 1 px status border (§3.12). Returns an
/// optional action response when `action` is provided.
pub fn banner(ui: &mut Ui, tone: Tone, message: &str, action: Option<&str>) -> Option<Response> {
    let width = ui.available_width();
    let pad = vec2(14.0, 10.0);
    let action_width = if action.is_some() { 96.0 } else { 0.0 };
    let galley = ui.painter().layout(
        message.to_owned(),
        theme::font_secondary(),
        theme::TEXT,
        width - pad.x * 2.0 - action_width,
    );
    let height = (galley.size().y + pad.y * 2.0).max(44.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(theme::RADIUS_CARD), tone.bg());
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_CARD),
        Stroke::new(theme::BORDER, tone.border()),
        StrokeKind::Inside,
    );
    painter.galley(
        Pos2::new(rect.left() + pad.x, rect.top() + pad.y),
        galley,
        theme::TEXT,
    );

    action.map(|label| {
        let action_rect = Rect::from_min_size(
            Pos2::new(rect.right() - pad.x - 80.0, rect.center().y - 14.0),
            vec2(80.0, 28.0),
        );
        let response = ui.interact(
            action_rect,
            Id::new(("banner-action", label)),
            Sense::click(),
        );
        let color = if response.hovered() {
            tone.fg()
        } else {
            theme::TEXT_SECONDARY
        };
        ui.painter().text(
            action_rect.center(),
            Align2::CENTER_CENTER,
            label,
            theme::font_secondary(),
            color,
        );
        response
    })
}

// ---------------------------------------------------------------------------
// Inputs (§3.7, §3.8)
// ---------------------------------------------------------------------------

/// Segmented control (Serie/Película, TorBox/Real-Debrid), §3.8.
pub fn segmented(ui: &mut Ui, id_salt: &str, options: &[&str], selected: &mut usize) -> Response {
    let height = 32.0;
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let painter = ui.painter().clone();

    painter.rect_filled(
        rect,
        CornerRadius::same(theme::RADIUS_CONTROL),
        theme::CANVAS,
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_CONTROL),
        Stroke::new(theme::BORDER, theme::BORDER_SUBTLE),
        StrokeKind::Inside,
    );

    let inner = rect.shrink(2.0);
    let segment_width = inner.width() / options.len().max(1) as f32;
    for (index, option) in options.iter().enumerate() {
        let segment = Rect::from_min_size(
            Pos2::new(inner.left() + segment_width * index as f32, inner.top()),
            vec2(segment_width, inner.height()),
        );
        let active = *selected == index;
        let hovered = response
            .hover_pos()
            .map(|pos| segment.contains(pos))
            .unwrap_or(false);

        if active {
            painter.rect_filled(
                segment,
                CornerRadius::same(theme::RADIUS_CHIP),
                theme::ACCENT_TINT,
            );
            painter.rect_stroke(
                segment,
                CornerRadius::same(theme::RADIUS_CHIP),
                Stroke::new(theme::BORDER, theme::ACCENT),
                StrokeKind::Inside,
            );
        } else if hovered {
            painter.rect_filled(
                segment,
                CornerRadius::same(theme::RADIUS_CHIP),
                theme::ELEVATED,
            );
        }

        painter.text(
            segment.center(),
            Align2::CENTER_CENTER,
            *option,
            if active {
                FontId::new(12.0, theme::font_brand().family)
            } else {
                theme::font_secondary()
            },
            if active {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            },
        );

        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
            && segment.contains(pos)
        {
            *selected = index;
        }
        let _ = id_salt;
    }
    response
}

// ---------------------------------------------------------------------------
// Progress (§3.9)
// ---------------------------------------------------------------------------

/// One download row's progress block, painted with fixed right-aligned columns:
/// bar (flexible) · `42 %` (40) · `1,3 GB / 3,0 GB` (88) · `24,6 MB/s` (76).
///
/// `ratio: None` renders the indeterminate shimmer while the debrid resolves.
pub fn progress_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    ratio: Option<f32>,
    percent_text: &str,
    bytes_text: &str,
    speed_text: &str,
) {
    let height = theme::PROGRESS_HEIGHT + 12.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let center_y = rect.center().y;

    let reserved = theme::COL_PERCENT + theme::COL_BYTES + theme::COL_SPEED + theme::SPACE_24;
    let bar_width = (width - reserved).max(80.0);
    let bar_rect = Rect::from_min_size(
        Pos2::new(rect.left(), center_y - theme::PROGRESS_HEIGHT / 2.0),
        vec2(bar_width, theme::PROGRESS_HEIGHT),
    );

    let radius = egui::CornerRadius::same((theme::PROGRESS_HEIGHT / 2.0) as u8);
    let painter = ui.painter();
    painter.rect_filled(bar_rect, radius, theme::PROGRESS_TRACK);

    match ratio {
        Some(value) => {
            let animated = ui.ctx().animate_value_with_time(
                Id::new(("progress", id_salt)),
                value.clamp(0.0, 1.0),
                0.25,
            );
            if animated > 0.0 {
                let filled = Rect::from_min_size(
                    bar_rect.min,
                    vec2(
                        (bar_rect.width() * animated).max(theme::PROGRESS_HEIGHT),
                        bar_rect.height(),
                    ),
                );
                painter.rect_filled(filled, radius, theme::PROGRESS_FILL);
            }
        }
        None => {
            let time = ui.input(|input| input.time) as f32;
            let phase = (time / 1.2) % 1.0;
            let block = bar_rect.width() * 0.30;
            let travel = bar_rect.width() + block;
            let left = bar_rect.left() - block + travel * phase;
            let visible = Rect::from_min_max(
                Pos2::new(left.max(bar_rect.left()), bar_rect.top()),
                Pos2::new((left + block).min(bar_rect.right()), bar_rect.bottom()),
            );
            if visible.width() > 0.0 {
                painter.rect_filled(visible, radius, theme::PROGRESS_FILL);
            }
            ui.ctx().request_repaint();
        }
    }

    // Right-aligned numeric columns, from the right edge inwards.
    let painter = ui.painter();
    let mut right = rect.right();
    painter.text(
        Pos2::new(right, center_y),
        Align2::RIGHT_CENTER,
        speed_text,
        theme::font_mono_small(),
        theme::TEXT_SECONDARY,
    );
    right -= theme::COL_SPEED;
    painter.text(
        Pos2::new(right - theme::SPACE_12, center_y),
        Align2::RIGHT_CENTER,
        bytes_text,
        theme::font_mono_small(),
        theme::TEXT_MUTED,
    );
    right -= theme::COL_BYTES + theme::SPACE_12;
    painter.text(
        Pos2::new(right, center_y),
        Align2::RIGHT_CENTER,
        percent_text,
        theme::font_mono(),
        theme::TEXT_SECONDARY,
    );
}

// ---------------------------------------------------------------------------
// Instrument-panel stat row (§3.4)
// ---------------------------------------------------------------------------

/// Summary strip: N tiles flush behind 1 px separators inside one card.
pub fn stat_row(ui: &mut Ui, tiles: &[(&str, String, Tone)]) {
    card_with_padding(ui, 0, |ui| {
        let width = ui.available_width();
        let (rect, _) =
            ui.allocate_exact_size(vec2(width, theme::STAT_TILE_HEIGHT), Sense::hover());
        top_highlight(ui, rect);

        let tile_width = width / tiles.len().max(1) as f32;
        for (index, (label_text, value, tone)) in tiles.iter().enumerate() {
            let tile = Rect::from_min_size(
                Pos2::new(rect.left() + tile_width * index as f32, rect.top()),
                vec2(tile_width, rect.height()),
            );
            if index > 0 {
                ui.painter().vline(
                    tile.left(),
                    (tile.top() + 16.0)..=(tile.bottom() - 16.0),
                    Stroke::new(1.0, theme::BORDER_SUBTLE),
                );
            }
            let inner = tile.shrink2(vec2(16.0, 14.0));
            ui.painter().text(
                Pos2::new(inner.left(), inner.top()),
                Align2::LEFT_TOP,
                *label_text,
                theme::font_caption(),
                theme::TEXT_MUTED,
            );
            ui.painter().text(
                Pos2::new(inner.left(), inner.top() + 18.0),
                Align2::LEFT_TOP,
                value,
                theme::font_stat(),
                if *tone == Tone::Neutral {
                    theme::TEXT
                } else {
                    tone.fg()
                },
            );
        }
    });
}

// ---------------------------------------------------------------------------
// Sidebar navigation (§3.1)
// ---------------------------------------------------------------------------

/// Sidebar navigation item: 34 px tall, 6 px radius, accent tint + rail when active.
pub fn nav_item(ui: &mut Ui, icon: NavIcon, label_text: &str, selected: bool) -> Response {
    let height = theme::NAV_ITEM_HEIGHT;
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let painter = ui.painter().clone();

    if selected {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_CONTROL),
            theme::ACCENT_TINT,
        );
    } else if response.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_CONTROL),
            theme::HOVER,
        );
    }

    if selected {
        let rail = Rect::from_min_size(
            Pos2::new(rect.left(), rect.top() + 4.0),
            vec2(3.0, rect.height() - 8.0),
        );
        painter.rect_filled(rail, CornerRadius::same(2), theme::ACCENT);
    }

    let icon_color = if selected {
        theme::ACCENT
    } else {
        theme::TEXT_MUTED
    };
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        vec2(16.0, 16.0),
    );
    paint_icon(&painter, icon_rect, icon, icon_color);

    painter.text(
        Pos2::new(rect.left() + 42.0, rect.center().y),
        Align2::LEFT_CENTER,
        label_text,
        if selected {
            FontId::new(13.0, theme::font_brand().family)
        } else {
            theme::font_body()
        },
        if selected {
            theme::TEXT
        } else {
            theme::TEXT_SECONDARY
        },
    );

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// Draw a 16x16 line icon with painter primitives.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: NavIcon, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let c = rect.center();
    match icon {
        NavIcon::Transfers => {
            let left = c.x - 3.5;
            let right = c.x + 3.5;
            painter.line_segment(
                [Pos2::new(left, c.y - 5.0), Pos2::new(left, c.y + 4.0)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(left - 2.0, c.y + 2.0), Pos2::new(left, c.y + 4.5)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(left + 2.0, c.y + 2.0), Pos2::new(left, c.y + 4.5)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(right, c.y - 4.0), Pos2::new(right, c.y + 5.0)],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(right - 2.0, c.y - 2.5),
                    Pos2::new(right, c.y - 5.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(right + 2.0, c.y - 2.5),
                    Pos2::new(right, c.y - 5.0),
                ],
                stroke,
            );
        }
        NavIcon::Search => {
            painter.circle_stroke(Pos2::new(c.x - 1.0, c.y - 1.0), 4.4, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x + 2.4, c.y + 2.4),
                    Pos2::new(c.x + 5.6, c.y + 5.6),
                ],
                stroke,
            );
        }
        NavIcon::Settings => {
            for (offset, knob) in [(-4.5, 1.5), (0.0, -2.5), (4.5, 3.0)] {
                let y = c.y + offset;
                painter.line_segment(
                    [Pos2::new(c.x - 5.5, y), Pos2::new(c.x + 5.5, y)],
                    Stroke::new(1.3, color),
                );
                painter.circle_filled(Pos2::new(c.x + knob, y), 1.8, color);
            }
        }
        NavIcon::Log => {
            for (index, width) in [9.0, 6.5, 8.0, 5.0].iter().enumerate() {
                let y = c.y - 4.5 + index as f32 * 3.0;
                painter.line_segment(
                    [Pos2::new(c.x - 5.5, y), Pos2::new(c.x - 5.5 + width, y)],
                    Stroke::new(1.3, color),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Empty state (§3.11)
// ---------------------------------------------------------------------------

/// Truncate `text` with an ellipsis so it fits `max_width` for `font`.
///
/// Used by the painter-based table where a `Label` cannot be used directly but
/// single-line truncation is required (no wrapping, no layout shift).
pub fn truncate_text(ui: &Ui, text: &str, font: &FontId, max_width: f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    let full = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), theme::TEXT);
    if full.size().x <= max_width {
        return text.to_owned();
    }
    let mut cut: String = text.to_owned();
    while !cut.is_empty() {
        cut.pop();
        let candidate = format!("{}…", cut.trim_end());
        let galley = ui
            .painter()
            .layout_no_wrap(candidate.clone(), font.clone(), theme::TEXT);
        if galley.size().x <= max_width {
            return candidate;
        }
    }
    "…".to_string()
}

/// Centered empty state: title + body (+ optional action). Returns true when the
/// action fired.
///
/// Painted directly into an allocated rect: nested `vertical_centered` +
/// fixed-size allocation inside a `ScrollArea` rendered nothing, so this keeps
/// the geometry explicit and testable.
pub fn empty_state(ui: &mut Ui, title: &str, body: &str, action: Option<&str>) -> bool {
    ui.add_space(72.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 190.0), Sense::hover());
    let painter = ui.painter();
    let center_x = rect.center().x;

    painter.text(
        Pos2::new(center_x, rect.top() + 16.0),
        Align2::CENTER_TOP,
        title,
        theme::font_section(),
        theme::TEXT,
    );
    painter.text(
        Pos2::new(center_x, rect.top() + 48.0),
        Align2::CENTER_TOP,
        body,
        theme::font_secondary(),
        theme::TEXT_MUTED,
    );

    let Some(label) = action else {
        return false;
    };
    let button_rect = Rect::from_center_size(
        Pos2::new(center_x, rect.top() + 118.0),
        vec2(132.0, theme::BUTTON_HEIGHT),
    );
    let response = ui.interact(
        button_rect,
        Id::new(("empty-state-action", label)),
        Sense::click(),
    );
    let fill = if response.hovered() {
        theme::ACCENT_HOVER
    } else {
        theme::ACCENT
    };
    painter.rect_filled(button_rect, CornerRadius::same(theme::RADIUS_CONTROL), fill);
    painter.text(
        button_rect.center(),
        Align2::CENTER_CENTER,
        label,
        theme::font_body(),
        theme::TEXT_ON_ACCENT,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(color: Color32) -> u32 {
        let [r, g, b, _] = color.to_array();
        r as u32 + g as u32 + b as u32
    }

    #[test]
    fn tones_are_distinct() {
        let tones = [
            Tone::Neutral,
            Tone::Accent,
            Tone::Success,
            Tone::Warning,
            Tone::Danger,
            Tone::Info,
        ];
        let mut seen = std::collections::HashSet::new();
        for tone in tones {
            assert!(
                seen.insert(tone.fg().to_array()),
                "{tone:?} duplicates a colour"
            );
        }
    }

    #[test]
    fn tone_tint_is_darker_than_foreground() {
        for tone in [
            Tone::Accent,
            Tone::Success,
            Tone::Danger,
            Tone::Info,
            Tone::Warning,
        ] {
            assert!(
                sum(tone.bg()) < sum(tone.fg()),
                "{tone:?} tint must be darker"
            );
        }
    }

    #[test]
    fn spec_status_colours_are_semantic() {
        let [r, g, b, _] = Tone::Danger.fg().to_array();
        assert!(r > g && r > b, "danger is red");
        let [r, g, b, _] = Tone::Success.fg().to_array();
        assert!(g > r && g > b, "success is green");
        let [r, g, b, _] = Tone::Info.fg().to_array();
        assert!(b > r && b > g, "info is blue");
    }
}
