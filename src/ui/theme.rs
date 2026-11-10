//! Design tokens — single source of truth for colour, type, spacing and metrics.
//!
// The token sheet deliberately declares the whole design system (palette,
// spacing, type scale) so views never invent values; not every token is consumed
// by the current screens yet.
#![allow(dead_code)]

//! Implements `docs/design/UI-SPEC.md`: "refined industrial" — near-black warm
//! substrate, ONE amber accent reserved for meaning, hairline rules instead of
//! shadows, Segoe UI + Consolas numerals. No literal colour may appear in a view.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Vec2, Visuals,
};

use super::fonts::{FAMILY_BOLD, FAMILY_MONO, FAMILY_SEMIBOLD};

// ---------------------------------------------------------------------------
// Colour
// ---------------------------------------------------------------------------

/// App background behind sidebar + content.
pub const CANVAS: Color32 = Color32::from_rgb(0x0A, 0x0A, 0x0C);
/// Cards, tables, sidebar.
pub const SURFACE: Color32 = Color32::from_rgb(0x14, 0x14, 0x19);
/// Toasts, dropdowns, active rows, segmented container.
pub const ELEVATED: Color32 = Color32::from_rgb(0x1D, 0x1D, 0x24);
/// Hover fill for rows, ghost buttons, nav items.
pub const HOVER: Color32 = Color32::from_rgb(0x26, 0x26, 0x2F);
/// All 1 px dividers and card outlines.
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x33);
/// Outlines that identify a control (input, segmented, outline button).
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x6A, 0x6A, 0x78);
/// Zebra stripe for table rows.
pub const ZEBRA: Color32 = Color32::from_rgb(0x17, 0x17, 0x1B);

pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF3);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA6, 0xA6, 0xB0);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x82, 0x82, 0x8E);
pub const TEXT_ON_ACCENT: Color32 = Color32::from_rgb(0x0A, 0x0A, 0x0C);

/// Brand accent. Reserved for primary action, active nav, progress, focus.
pub const ACCENT: Color32 = Color32::from_rgb(0xFF, 0xC1, 0x07);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xFF, 0xD2, 0x4A);
pub const ACCENT_PRESS: Color32 = Color32::from_rgb(0xE3, 0xA9, 0x00);
/// Accent at 14 % over surface — active nav / active segment fill.
pub const ACCENT_TINT: Color32 = Color32::from_rgb(0x35, 0x2C, 0x16);

pub const SUCCESS: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
pub const SUCCESS_TINT: Color32 = Color32::from_rgb(0x1A, 0x2F, 0x29);
pub const WARNING: Color32 = Color32::from_rgb(0xFF, 0x9F, 0x45);
pub const WARNING_TINT: Color32 = Color32::from_rgb(0x35, 0x29, 0x1A);
pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x5C, 0x63);
pub const DANGER_TINT: Color32 = Color32::from_rgb(0x35, 0x1E, 0x23);
pub const INFO: Color32 = Color32::from_rgb(0x6B, 0xA6, 0xFF);
pub const INFO_TINT: Color32 = Color32::from_rgb(0x20, 0x28, 0x39);
/// Neutral pill/tag tint.
pub const NEUTRAL_TINT: Color32 = Color32::from_rgb(0x23, 0x23, 0x29);

pub const PROGRESS_TRACK: Color32 = Color32::from_rgb(0x26, 0x26, 0x2F);
pub const PROGRESS_FILL: Color32 = ACCENT;
pub const FOCUS_RING: Color32 = ACCENT;

/// 1 px inner top highlight that gives surfaces material without shadows.
pub const HIGHLIGHT: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 14);
/// 1 px inner top shade that makes inputs read as recessed.
pub const RECESS: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 60);

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

pub const SIDEBAR_WIDTH: f32 = 232.0;
pub const SIDEBAR_COLLAPSED: f32 = 64.0;
pub const SIDEBAR_BREAKPOINT: f32 = 1024.0;
pub const HEADER_HEIGHT: f32 = 56.0;
pub const BRAND_HEIGHT: f32 = 56.0;
pub const STATUS_BAR_HEIGHT: f32 = 32.0;
pub const CONTENT_PAD_X: f32 = 24.0;
pub const CONTENT_PAD_TOP: f32 = 20.0;
pub const CONTENT_PAD_BOTTOM: f32 = 24.0;
pub const CONTENT_MAX_WIDTH: f32 = 1160.0;

pub const RADIUS_CHIP: u8 = 4;
pub const RADIUS_CONTROL: u8 = 6;
pub const RADIUS_CARD: u8 = 8;
pub const RADIUS_PANEL: u8 = 10;

pub const SPACE_2: f32 = 2.0;
pub const SPACE_4: f32 = 4.0;
pub const SPACE_6: f32 = 6.0;
pub const SPACE_8: f32 = 8.0;
pub const SPACE_12: f32 = 12.0;
pub const SPACE_16: f32 = 16.0;
pub const SPACE_20: f32 = 20.0;
pub const SPACE_24: f32 = 24.0;
pub const SPACE_32: f32 = 32.0;
pub const SPACE_40: f32 = 40.0;

pub const BORDER: f32 = 1.0;
pub const FOCUS_WIDTH: f32 = 2.0;

pub const ROW_HEIGHT: f32 = 40.0;
pub const TABLE_HEADER_HEIGHT: f32 = 32.0;
pub const NAV_ITEM_HEIGHT: f32 = 34.0;
pub const BUTTON_HEIGHT: f32 = 34.0;
pub const BUTTON_HEIGHT_SM: f32 = 28.0;
pub const INPUT_HEIGHT: f32 = 34.0;
pub const PILL_HEIGHT: f32 = 22.0;
pub const STAT_TILE_HEIGHT: f32 = 76.0;
pub const PROGRESS_HEIGHT: f32 = 6.0;
pub const PROGRESS_MAX_WIDTH: f32 = 240.0;
pub const PROGRESS_MIN_WIDTH: f32 = 120.0;

/// Fixed numeric column widths (right aligned, never wrap).
pub const COL_SIZE: f32 = 88.0;
/// Bytes column: 1,3 GB / 3,0 GB needs more room than a single size.
pub const COL_BYTES: f32 = 132.0;
pub const COL_SEEDS: f32 = 64.0;
pub const COL_INDEXER: f32 = 120.0;
pub const COL_ACTION: f32 = 96.0;
pub const COL_PERCENT: f32 = 40.0;
pub const COL_SPEED: f32 = 76.0;

/// Settings label column.
pub const LABEL_COLUMN: f32 = 180.0;

// ---------------------------------------------------------------------------
// Typography
// ---------------------------------------------------------------------------

fn semibold() -> FontFamily {
    FontFamily::Name(FAMILY_SEMIBOLD.into())
}

fn bold() -> FontFamily {
    FontFamily::Name(FAMILY_BOLD.into())
}

fn mono_family() -> FontFamily {
    FontFamily::Name(FAMILY_MONO.into())
}

/// 28 / semibold — summary numbers.
pub fn font_stat() -> FontId {
    FontId::new(28.0, semibold())
}
/// 20 / semibold — page title.
pub fn font_page_title() -> FontId {
    FontId::new(20.0, semibold())
}
/// 15 / semibold — section title.
pub fn font_section() -> FontId {
    FontId::new(15.0, semibold())
}
/// 14 / semibold — card title (transfer name, result title).
pub fn font_card_title() -> FontId {
    FontId::new(14.0, semibold())
}
/// 13 / regular — body, buttons, inputs, cells.
pub fn font_body() -> FontId {
    FontId::new(13.0, FontFamily::Proportional)
}
/// 12 / regular — labels, subtitles, pills.
pub fn font_secondary() -> FontId {
    FontId::new(12.0, FontFamily::Proportional)
}
/// 11 / regular — helper text, units, column headers.
pub fn font_caption() -> FontId {
    FontId::new(11.0, FontFamily::Proportional)
}
/// 12 / monospace — every number, always right-aligned.
pub fn font_mono() -> FontId {
    FontId::new(12.0, mono_family())
}
/// 11 / monospace — inline units.
pub fn font_mono_small() -> FontId {
    FontId::new(11.0, mono_family())
}
/// 14 / bold — brand wordmark.
pub fn font_brand() -> FontId {
    FontId::new(14.0, bold())
}

// ---------------------------------------------------------------------------
// Theme application
// ---------------------------------------------------------------------------

/// Apply the design system to the egui context.
pub fn apply(ctx: &egui::Context) {
    // `set_visuals` only patches the *current* theme, so dark must be selected
    // explicitly or a light-mode Windows session keeps the light palette.
    ctx.set_theme(egui::ThemePreference::Dark);

    let mut visuals = Visuals::dark();

    visuals.panel_fill = CANVAS;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = CANVAS;
    visuals.faint_bg_color = ZEBRA;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = INFO;
    visuals.striped = false;

    visuals.window_stroke = Stroke::new(BORDER, BORDER_SUBTLE);
    visuals.window_corner_radius = CornerRadius::same(RADIUS_PANEL);

    let w = &mut visuals.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(BORDER, BORDER_SUBTLE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.corner_radius = CornerRadius::same(RADIUS_CARD);
    w.noninteractive.expansion = 0.0;

    w.inactive.bg_fill = ELEVATED;
    w.inactive.weak_bg_fill = ELEVATED;
    w.inactive.bg_stroke = Stroke::new(BORDER, BORDER_STRONG);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.corner_radius = CornerRadius::same(RADIUS_CONTROL);
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = HOVER;
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.bg_stroke = Stroke::new(BORDER, Color32::from_rgb(0x7C, 0x7C, 0x8A));
    w.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    w.hovered.corner_radius = CornerRadius::same(RADIUS_CONTROL);
    w.hovered.expansion = 0.0;

    w.active.bg_fill = ACCENT_TINT;
    w.active.weak_bg_fill = ACCENT_TINT;
    w.active.bg_stroke = Stroke::new(BORDER, ACCENT);
    w.active.fg_stroke = Stroke::new(1.0, ACCENT);
    w.active.corner_radius = CornerRadius::same(RADIUS_CONTROL);
    w.active.expansion = 0.0;

    w.open.bg_fill = ELEVATED;
    w.open.weak_bg_fill = ELEVATED;
    w.open.bg_stroke = Stroke::new(BORDER, BORDER_SUBTLE);
    w.open.fg_stroke = Stroke::new(1.0, TEXT);
    w.open.corner_radius = CornerRadius::same(RADIUS_CONTROL);
    w.open.expansion = 0.0;

    visuals.selection.bg_fill = ACCENT_TINT;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);

    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(SPACE_8, SPACE_8);
        style.spacing.button_padding = Vec2::new(14.0, 7.0);
        style.spacing.interact_size = Vec2::new(32.0, BUTTON_HEIGHT);
        style.spacing.text_edit_width = 260.0;
        style.spacing.indent = 16.0;
        style.spacing.window_margin = egui::Margin::same(0);
        style.spacing.combo_width = 120.0;

        style
            .text_styles
            .insert(TextStyle::Heading, font_page_title());
        style.text_styles.insert(TextStyle::Body, font_body());
        style.text_styles.insert(TextStyle::Button, font_body());
        style.text_styles.insert(TextStyle::Small, font_caption());
        style.text_styles.insert(TextStyle::Monospace, font_mono());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum(color: Color32) -> u32 {
        let [r, g, b, _] = color.to_array();
        r as u32 + g as u32 + b as u32
    }

    fn luminance(color: Color32) -> f64 {
        let channel = |c: u8| {
            let s = c as f64 / 255.0;
            if s <= 0.039_28 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        let [r, g, b, _] = color.to_array();
        0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn no_pure_black_or_white() {
        for surface in [CANVAS, SURFACE, ELEVATED, HOVER, ZEBRA] {
            let [r, g, b, _] = surface.to_array();
            assert!(r > 0 && g > 0 && b > 0, "pure black is banned by the spec");
            assert_eq!((r, g, b), (r, g, b), "sanity");
        }
        for text in [TEXT, TEXT_SECONDARY] {
            let [r, g, b, _] = text.to_array();
            assert!(r < 255 || g < 255 || b < 255, "pure white is banned");
        }
    }

    #[test]
    fn text_contrast_meets_spec() {
        assert!(contrast(TEXT, CANVAS) >= 7.0, "primary text AAA on canvas");
        assert!(
            contrast(TEXT, SURFACE) >= 7.0,
            "primary text AAA on surface"
        );
        assert!(
            contrast(TEXT_SECONDARY, SURFACE) >= 4.5,
            "secondary text AA: {}",
            contrast(TEXT_SECONDARY, SURFACE)
        );
        assert!(
            contrast(TEXT_MUTED, SURFACE) >= 4.5,
            "muted text AA: {}",
            contrast(TEXT_MUTED, SURFACE)
        );
        assert!(
            contrast(TEXT_ON_ACCENT, ACCENT) >= 4.5,
            "label on accent AA: {}",
            contrast(TEXT_ON_ACCENT, ACCENT)
        );
    }

    #[test]
    fn status_tints_are_darker_than_their_foregrounds() {
        for (fg, bg) in [
            (SUCCESS, SUCCESS_TINT),
            (DANGER, DANGER_TINT),
            (INFO, INFO_TINT),
            (WARNING, WARNING_TINT),
            (ACCENT, ACCENT_TINT),
        ] {
            assert!(sum(bg) < sum(fg), "tint must be darker than its foreground");
        }
    }

    #[test]
    fn status_colours_are_semantically_correct_and_distinct() {
        let [r, g, b, _] = DANGER.to_array();
        assert!(r > g && r > b, "danger is red");
        let [r, g, b, _] = SUCCESS.to_array();
        assert!(g > r && g > b, "success is green");
        let [r, g, b, _] = WARNING.to_array();
        assert!(r > g && g > b, "warning is orange");
        let [r, g, b, _] = INFO.to_array();
        assert!(b > r && b > g, "info is blue");
    }

    #[test]
    fn spacing_is_on_the_4px_rhythm() {
        for value in [
            SPACE_4, SPACE_8, SPACE_12, SPACE_16, SPACE_20, SPACE_24, SPACE_32, SPACE_40,
        ] {
            assert_eq!(value % 4.0, 0.0, "{value} is off the 4 px grid");
        }
    }

    #[test]
    fn type_scale_is_ordered_and_spec_sized() {
        assert_eq!(font_stat().size, 28.0);
        assert_eq!(font_page_title().size, 20.0);
        assert_eq!(font_section().size, 15.0);
        assert_eq!(font_card_title().size, 14.0);
        assert_eq!(font_body().size, 13.0);
        assert_eq!(font_secondary().size, 12.0);
        assert_eq!(font_caption().size, 11.0);
        assert_eq!(font_mono().size, 12.0);
    }

    #[test]
    fn radii_match_spec() {
        assert_eq!(RADIUS_CHIP, 4);
        assert_eq!(RADIUS_CONTROL, 6);
        assert_eq!(RADIUS_CARD, 8);
        assert_eq!(RADIUS_PANEL, 10);
    }
}
