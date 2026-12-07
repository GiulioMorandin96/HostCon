//! Colour emoji for the folder icons: Windows' own Segoe UI Emoji, in a font family of its
//! own, read from the Windows fonts folder only the first time a colour icon is drawn.
//! Nothing is bundled in the exe; black and white icons use egui's fonts and never load it.
//! It does not choose or draw the icons: that is `ui`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{
    self, FallbackRequest, FontData, FontDefinitions, FontFamily, FontInsert, FontPriority,
    FontProvider, InsertFontFamily,
};

/// Name of the font family of the colour icons.
const FAMILY: &str = "hostcon-color-emoji";
const FONT_FILE: &str = "seguiemj.ttf";

/// The font family whose glyphs come from Segoe UI Emoji, in colour.
pub fn family() -> FontFamily {
    FontFamily::Name(FAMILY.into())
}

/// Declares the colour family (empty until a colour icon is drawn) and the provider that
/// fills it. Once per context.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.families.insert(family(), Vec::new());
    ctx.set_fonts(fonts);
    ctx.add_font_provider(Arc::new(WindowsEmoji::default()));
}

#[derive(Default)]
struct WindowsEmoji {
    /// Read once: a glyph the font lacks must not load the file again.
    tried: AtomicBool,
}

impl FontProvider for WindowsEmoji {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        if *request.family != family() || self.tried.swap(true, Ordering::Relaxed) {
            return None;
        }
        // Without the font (very unusual on Windows 10/11) the colour icons show a box.
        let bytes = std::fs::read(fonts_folder().join(FONT_FILE)).ok()?;
        Some(FontInsert::new(
            "Segoe UI Emoji",
            FontData::from_owned(bytes),
            vec![InsertFontFamily {
                family: family(),
                priority: FontPriority::Lowest,
            }],
        ))
    }
}

/// `%WINDIR%\Fonts`.
fn fonts_folder() -> PathBuf {
    let windows = std::env::var_os("WINDIR")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(windows).join("Fonts")
}
