//! System font loading.
//!
//! egui ships Ubuntu-Light, which reads as a developer tool on Windows. This
//! module loads the **native Windows UI typeface (Segoe UI)** plus its semibold
//! and bold weights, and Cascadia Mono for aligned numbers — the same fonts a
//! Windows product UI uses. egui's built-in fonts stay as fallback so emoji and
//! glyphs we did not bundle still render.
//!
//! True weights need separate font files: egui does not synthesise bold. So the
//! semibold/bold faces are exposed as custom families (`ui_semibold`, `ui_bold`)
//! and used through [`crate::ui::theme`] helpers.

use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

/// Custom family names registered by this module.
pub const FAMILY_SEMIBOLD: &str = "ui_semibold";
pub const FAMILY_BOLD: &str = "ui_bold";
/// Named monospace family, used for every number so digits align.
pub const FAMILY_MONO: &str = "ui_mono";

/// Font files probed, in order, for each role.
const REGULAR: &[&str] = &["segoeui.ttf", "arial.ttf"];
const SEMIBOLD: &[&str] = &["seguisb.ttf", "segoeuib.ttf"];
const BOLD: &[&str] = &["segoeuib.ttf", "seguisb.ttf"];
const MONO: &[&str] = &["CascadiaMono.ttf", "cascadiamono.ttf", "consola.ttf"];

/// Outcome of installing fonts, useful for logs and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FontReport {
    pub regular: bool,
    pub semibold: bool,
    pub bold: bool,
    pub mono: bool,
}

impl FontReport {
    #[allow(dead_code)]
    pub fn complete(&self) -> bool {
        self.regular && self.mono
    }

    pub fn summary(&self) -> String {
        let mark = |ok: bool| if ok { "sí" } else { "no" };
        format!(
            "Segoe UI: {}, semibold: {}, bold: {}, mono: {}",
            mark(self.regular),
            mark(self.semibold),
            mark(self.bold),
            mark(self.mono)
        )
    }
}

/// Install the Windows system fonts into `ctx`, keeping egui's defaults as
/// fallback. Never fails: falls back silently to the built-in faces.
pub fn install(ctx: &egui::Context) -> FontReport {
    let mut definitions = FontDefinitions::default();
    let mut report = FontReport::default();

    if let Some(bytes) = read_first(REGULAR) {
        definitions.font_data.insert(
            "ui_regular".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        prepend(&mut definitions, FontFamily::Proportional, "ui_regular");
        report.regular = true;
    }

    if let Some(bytes) = read_first(SEMIBOLD) {
        definitions.font_data.insert(
            "ui_semibold".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        definitions.families.insert(
            FontFamily::Name(FAMILY_SEMIBOLD.into()),
            vec!["ui_semibold".to_owned()],
        );
        report.semibold = true;
    }

    if let Some(bytes) = read_first(BOLD) {
        definitions
            .font_data
            .insert("ui_bold".to_owned(), Arc::new(FontData::from_owned(bytes)));
        definitions.families.insert(
            FontFamily::Name(FAMILY_BOLD.into()),
            vec!["ui_bold".to_owned()],
        );
        report.bold = true;
    }

    if let Some(bytes) = read_first(MONO) {
        definitions
            .font_data
            .insert("ui_mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
        prepend(&mut definitions, FontFamily::Monospace, "ui_mono");
        definitions.families.insert(
            FontFamily::Name(FAMILY_MONO.into()),
            vec!["ui_mono".to_owned()],
        );
        report.mono = true;
    }

    ctx.set_fonts(definitions);
    report
}

/// Put `name` first in `family` so it wins over egui's bundled face while the
/// bundled one stays available for missing glyphs.
fn prepend(definitions: &mut FontDefinitions, family: FontFamily, name: &str) {
    let entry = definitions.families.entry(family).or_default();
    entry.retain(|existing| existing != name);
    entry.insert(0, name.to_owned());
}

fn read_first(candidates: &[&str]) -> Option<Vec<u8>> {
    let fonts_dir = std::path::Path::new("C:/Windows/Fonts");
    for candidate in candidates {
        let path = fonts_dir.join(candidate);
        if let Ok(bytes) = std::fs::read(&path)
            && !bytes.is_empty()
        {
            tracing::debug!(font = %path.display(), bytes = bytes.len(), "fuente del sistema cargada");
            return Some(bytes);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_marks_completeness() {
        let partial = FontReport {
            regular: true,
            mono: false,
            ..Default::default()
        };
        assert!(!partial.complete());
        let full = FontReport {
            regular: true,
            mono: true,
            ..Default::default()
        };
        assert!(full.complete());
        assert!(full.summary().contains("Segoe UI: sí"));
    }

    #[test]
    fn missing_font_files_are_not_an_error() {
        assert!(read_first(&["definitely-not-a-font.ttf"]).is_none());
    }

    /// On Windows the system faces must be found; this catches a typo in a file
    /// name that would otherwise silently degrade the whole UI.
    #[test]
    fn windows_system_fonts_are_available() {
        let report_regular = read_first(REGULAR).is_some();
        let report_mono = read_first(MONO).is_some();
        assert!(
            report_regular,
            "no se encontró ninguna fuente de UI (segoeui.ttf)"
        );
        assert!(report_mono, "no se encontró ninguna fuente monoespaciada");
    }
}
