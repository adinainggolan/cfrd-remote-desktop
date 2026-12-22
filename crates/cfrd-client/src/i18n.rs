use eframe::egui;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    Id,
    En,
    Zh,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::Id, Language::En, Language::Zh];

    pub fn short_label(self) -> &'static str {
        match self {
            Language::Id => "ID",
            Language::En => "EN",
            Language::Zh => "中文",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Language::Id => "Indonesia",
            Language::En => "English",
            Language::Zh => "中文 (简体)",
        }
    }

    #[inline]
    pub fn tr(self, id: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        match self {
            Language::Id => id,
            Language::En => en,
            Language::Zh => zh,
        }
    }
}

/// Load a system CJK fallback font into egui so Simplified Chinese (`中文`) renders cleanly
/// on Android, Ubuntu/Linux, Windows, and macOS without bloating binary size.
pub fn install_cjk_fallback_font(ctx: &egui::Context) {
    let candidates: &[&str] = if cfg!(target_os = "android") {
        &[
            "/system/fonts/NotoSansCJK-Regular.ttc",
            "/system/fonts/DroidSansFallback.ttf",
        ]
    } else if cfg!(target_os = "windows") {
        &[
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\msyh.ttf",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\simsun.ttc",
        ]
    } else if cfg!(target_os = "macos") {
        &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        ]
    } else {
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/arphic/uming.ttc",
        ]
    };

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            if bytes.is_empty() {
                continue;
            }
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cfrd_cjk".to_owned(), egui::FontData::from_owned(bytes));
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                fam.push("cfrd_cjk".to_owned());
            }
            if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                fam.push("cfrd_cjk".to_owned());
            }
            ctx.set_fonts(fonts);
            info!("Loaded CJK fallback font from {path}");
            return;
        }
    }
    warn!("No system CJK font found; Chinese characters may fall back to default glyphs");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_three_languages_cleanly() {
        assert_eq!(Language::Id.tr("Hubungkan", "Connect", "连接"), "Hubungkan");
        assert_eq!(Language::En.tr("Hubungkan", "Connect", "连接"), "Connect");
        assert_eq!(Language::Zh.tr("Hubungkan", "Connect", "连接"), "连接");
    }
}
